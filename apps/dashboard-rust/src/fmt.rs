//! Formatting helpers that reproduce the React dashboard's `Intl.NumberFormat("en-US", …)` output
//! without pulling an internationalisation crate into the wasm bundle.

/// `encodeURIComponent`, for the `next=` and `email=` query parameters.
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn group(int: &str) -> String {
    let mut out = String::with_capacity(int.len() + int.len() / 3);
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `n.toLocaleString("en-US")`: grouped, no decimals, `-` for negatives.
pub fn int(n: f64) -> String {
    let rounded = n.round() as i64;
    let sign = if rounded < 0 { "-" } else { "" };
    format!("{sign}{}", group(&rounded.unsigned_abs().to_string()))
}

/// `formatUsd(n, true)` in USD with the React dashboard's minus sign: `$1,234.50`, `−$5.00`.
pub fn usd(n: f64) -> String {
    let sign = if n < 0.0 { "−" } else { "" };
    let cents = (n.abs() * 100.0).round() as i64;
    format!(
        "{sign}${}.{:02}",
        group(&(cents / 100).to_string()),
        cents % 100
    )
}

/// The whole part and the cents of [`usd`], for the Overview card's `<small>.50</small>`.
pub fn usd_parts(n: f64) -> (String, String) {
    let value = usd(n);
    match value.split_once('.') {
        Some((whole, cents)) => (whole.to_string(), cents.to_string()),
        None => (value, "00".to_string()),
    }
}

/// A percentage change the way `Overview.tsx`'s `Delta` renders it: `+12.3%`, `−4.0%`, `0.0%`.
pub fn percent_change(current: f64, previous: f64) -> String {
    let pct = (current - previous) / previous.abs() * 100.0;
    let sign = if pct > 0.0 {
        "+"
    } else if pct < 0.0 {
        "−"
    } else {
        ""
    };
    format!("{sign}{:.1}%", pct.abs())
}

/// `formatUsd` with the plain hyphen `Intl.NumberFormat` uses for a negative amount (`-5.3%`, `-$120`).
pub fn usd_locale(n: f64, cents: bool) -> String {
    let sign = if n < 0.0 { "-" } else { "" };
    let abs = n.abs();
    if cents {
        let hundredths = (abs * 100.0).round() as i64;
        format!(
            "{sign}${}.{:02}",
            group(&(hundredths / 100).to_string()),
            hundredths % 100
        )
    } else {
        format!("{sign}${}", group(&(abs.round() as i64).to_string()))
    }
}

/// `relative()` from `lib/customers.ts`: "in 3 days", "24 h ago", "16 min ago".
pub fn relative(ms: f64, now: f64) -> String {
    if ms == 0.0 {
        return "—".to_string();
    }
    let diff = ms - now;
    let seconds = (diff.abs() / 1000.0).round();
    let value = if seconds < 60.0 {
        format!("{seconds}s")
    } else if seconds < 3600.0 {
        format!("{} min", (seconds / 60.0).round())
    } else if seconds < 172_800.0 {
        format!("{} h", (seconds / 3600.0).round())
    } else {
        format!("{} days", (seconds / 86400.0).round())
    };
    if diff >= 0.0 {
        format!("in {value}")
    } else {
        format!("{value} ago")
    }
}

/// `fmt.ago` from `lib/api.ts`: "16 min ago", "2 days ago", "never".
pub fn ago(ms: f64, now: f64) -> String {
    if ms == 0.0 {
        return "never".to_string();
    }
    let seconds = ((now - ms) / 1000.0).round().max(0.0);
    if seconds < 60.0 {
        return format!("{seconds}s ago");
    }
    let minutes = (seconds / 60.0).round();
    if minutes < 60.0 {
        return format!("{minutes} min ago");
    }
    let hours = (minutes / 60.0).round();
    if hours < 48.0 {
        return format!("{hours} h ago");
    }
    format!("{} days ago", (hours / 24.0).round())
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `fmt.dateTime`: "Nov 29, 2026, 2:31 AM" in the browser's time zone, like `toLocaleString("en-US")`.
pub fn date_time(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let month = MONTHS.get(date.get_month() as usize).copied().unwrap_or("");
    let hours = date.get_hours();
    let hour = if hours.is_multiple_of(12) {
        12
    } else {
        hours % 12
    };
    let suffix = if hours < 12 { "AM" } else { "PM" };
    format!(
        "{month} {}, {}, {hour}:{:02} {suffix}",
        date.get_date(),
        date.get_full_year(),
        date.get_minutes()
    )
}

/// `toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" })`: "2:31 AM".
pub fn time_h_m(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let hours = date.get_hours();
    let hour = if hours.is_multiple_of(12) {
        12
    } else {
        hours % 12
    };
    let suffix = if hours < 12 { "AM" } else { "PM" };
    format!("{hour}:{:02} {suffix}", date.get_minutes())
}

/// `shortId` from `lib/customers.ts`: short ids stay, long ones become `abcde…1234`.
pub fn short_id(id: &str) -> String {
    if id.chars().count() <= 14 {
        return id.to_string();
    }
    let body = id.strip_prefix("$RCAnonymousID:").unwrap_or(id);
    let chars = body.chars().collect::<Vec<_>>();
    let first = chars.iter().take(5).collect::<String>();
    let last = chars
        .iter()
        .skip(chars.len().saturating_sub(4))
        .collect::<String>();
    format!("{first}…{last}")
}

/// A two-letter country as its flag emoji (`flag()` in `lib/customers.ts`).
pub fn flag(country: &str) -> String {
    if country.len() != 2 || !country.chars().all(|c| c.is_ascii_alphabetic()) {
        return String::new();
    }
    country
        .to_ascii_uppercase()
        .chars()
        .map(|c| char::from_u32(0x1F1E6 + (c as u32 - 'A' as u32)).unwrap_or('\u{FFFD}'))
        .collect()
}

/// `storeLabel` from `lib/customers.ts`.
pub fn store_label(store: &str) -> String {
    let label = match store {
        "app_store" => "App Store",
        "mac_app_store" => "Mac App Store",
        "play_store" => "Google Play",
        "amazon" => "Amazon",
        "stripe" => "Stripe",
        "rc_billing" => "Web",
        "promotional" => "Promotional",
        "test_store" => "Test Store",
        "paddle" => "Paddle",
        "roku" => "Roku",
        "galaxy" => "Galaxy Store",
        "external" => "External",
        _ => store,
    };
    label.to_string()
}

/// `new Date(ms).getTime()` for "now".
pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// `fmt.date`: "Nov 30, 2026".
pub fn date(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let month = MONTHS.get(date.get_month() as usize).copied().unwrap_or("");
    format!("{month} {}, {}", date.get_date(), date.get_full_year())
}

/// `shortDate` in `CustomerDetail.tsx`: "Nov 30" this year, "Nov 30, 2025" otherwise.
pub fn short_date(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let month = MONTHS.get(date.get_month() as usize).copied().unwrap_or("");
    let now = js_sys::Date::new_0();
    if date.get_full_year() == now.get_full_year() {
        format!("{month} {}", date.get_date())
    } else {
        format!("{month} {}, {}", date.get_date(), date.get_full_year())
    }
}

/// `countNote` from `lib/customers.ts`: the note under a list's summary cards while a background
/// count runs, or how old the stored one is.
pub fn count_note(counting: bool, counted_at: Option<f64>, now: f64) -> Option<String> {
    if counting {
        return Some(
            "Counting every customer. The numbers appear here in a minute or two.".to_string(),
        );
    }
    counted_at
        .filter(|at| now - at > 120_000.0)
        .map(|at| format!("Exact count of every customer, made {}.", relative(at, now)))
}
