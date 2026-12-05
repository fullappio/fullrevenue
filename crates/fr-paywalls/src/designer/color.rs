//! Colour helpers for the AI paywall designer (`designer/color.ts`): WCAG 2 contrast, mixing, and
//! moving a colour until it reads on its background. Colours are `"#rrggbb"` (an `"#rrggbbaa"` alpha
//! is composited over the background first).

/// `Math.round`: halves go up.
pub(crate) fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `[r, g, b, alpha]` of `"#rgb"`, `"#rrggbb"` or `"#rrggbbaa"` (optional `#`), or `None`.
pub fn parse_hex(color: &str) -> Option<[f64; 4]> {
    let trimmed = color.trim();
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed).to_lowercase();
    if !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |s: &str| u8::from_str_radix(s, 16).map(f64::from).ok();
    match body.len() {
        3 => {
            let chars: Vec<char> = body.chars().collect();
            let pair = |c: char| channel(&format!("{c}{c}"));
            Some([pair(chars[0])?, pair(chars[1])?, pair(chars[2])?, 1.0])
        }
        6 | 8 => Some([
            channel(&body[0..2])?,
            channel(&body[2..4])?,
            channel(&body[4..6])?,
            if body.len() == 8 {
                channel(&body[6..8])? / 255.0
            } else {
                1.0
            },
        ]),
        _ => None,
    }
}

fn hex2(n: f64) -> String {
    format!("{:02x}", js_round(n).clamp(0.0, 255.0) as u8)
}

pub fn to_hex(r: f64, g: f64, b: f64) -> String {
    format!("#{}{}{}", hex2(r), hex2(g), hex2(b))
}

/// A valid `"#rrggbb"`, or the fallback.
pub fn clean_hex(color: &str, fallback: &str) -> String {
    match parse_hex(color) {
        Some(p) => to_hex(p[0], p[1], p[2]),
        None => fallback.to_owned(),
    }
}

/// `a` composited over the opaque `under`.
pub fn over(a: &str, under: &str) -> String {
    match (parse_hex(a), parse_hex(under)) {
        (Some(x), Some(u)) => to_hex(
            x[0] * x[3] + u[0] * (1.0 - x[3]),
            x[1] * x[3] + u[1] * (1.0 - x[3]),
            x[2] * x[3] + u[2] * (1.0 - x[3]),
        ),
        _ => clean_hex(a, "#000000"),
    }
}

/// `a` moved towards `b` by `t` (0: a, 1: b).
pub fn mix(a: &str, b: &str, t: f64) -> String {
    let x = parse_hex(a).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let y = parse_hex(b).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    to_hex(
        x[0] + (y[0] - x[0]) * t,
        x[1] + (y[1] - x[1]) * t,
        x[2] + (y[2] - x[2]) * t,
    )
}

pub fn with_alpha(color: &str, alpha: f64) -> String {
    format!("{}{}", clean_hex(color, "#000000"), hex2(alpha * 255.0))
}

/// WCAG relative luminance (0 black … 1 white).
pub fn luminance(color: &str) -> f64 {
    let p = parse_hex(color).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let ch = |v: f64| {
        let s = v / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(p[0]) + 0.7152 * ch(p[1]) + 0.0722 * ch(p[2])
}

/// WCAG contrast ratio of two opaque colours (1 … 21).
pub fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The lowest contrast of `fg` against any of `bgs`; `Infinity` for none, like `Math.min()`.
pub fn worst_contrast(fg: &str, bgs: &[String]) -> f64 {
    bgs.iter()
        .map(|b| contrast(&over(fg, b), b))
        .fold(f64::INFINITY, f64::min)
}

pub fn is_dark(color: &str) -> bool {
    luminance(color) < 0.18
}

/// `fg` itself when it reaches `min` against every background; otherwise `fg` moved step by step
/// towards white or black (whichever reads better) until it does. Falls back to pure black or white.
pub fn readable(fg: &str, bgs: &[String], min: f64) -> String {
    let f = clean_hex(fg, "#000000");
    if bgs.is_empty() || worst_contrast(&f, bgs) >= min {
        return f;
    }
    let avg = bgs.iter().map(|b| luminance(b)).sum::<f64>() / bgs.len() as f64;
    let targets = if avg < 0.4 {
        ["#ffffff", "#000000"]
    } else {
        ["#000000", "#ffffff"]
    };
    for target in targets {
        for i in 1..=20 {
            let c = mix(&f, target, f64::from(i) / 20.0);
            if worst_contrast(&c, bgs) >= min {
                return c;
            }
        }
    }
    if worst_contrast("#ffffff", bgs) >= worst_contrast("#000000", bgs) {
        "#ffffff".to_owned()
    } else {
        "#000000".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_and_readable_match_wcag() {
        assert!((contrast("#000000", "#ffffff") - 21.0).abs() < 1e-9);
        assert_eq!(clean_hex("#ABC", "x"), "#aabbcc");
        assert_eq!(over("#00000080", "#ffffff"), "#7f7f7f");
        let grey = readable("#999999", &["#ffffff".to_owned()], 4.5);
        assert!(worst_contrast(&grey, &["#ffffff".to_owned()]) >= 4.5);
    }
}
