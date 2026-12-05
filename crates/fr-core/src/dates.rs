//! Dates on the wire, matching JavaScript `Date`.
//!
//! Two formats matter:
//! - `Date.prototype.toISOString()`: `YYYY-MM-DDTHH:MM:SS.mmmZ`, always three fractional digits and
//!   always `Z` (UTC). [`format_iso_ms`] and [`IsoMs`] produce exactly that.
//! - RevenueCat's wire dates: the same string with milliseconds stripped, `YYYY-MM-DDTHH:MM:SSZ`.
//!   [`format_rc`], [`rc_date`] and [`RcDate`] produce exactly that (`dates.ts`'s `rcDate`).
//!
//! Every value is normalized to millisecond precision, like a JavaScript `Date`, so a `DateTime`
//! built from a microsecond timestamp cannot leak digits JavaScript would have dropped.

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A JavaScript date, serialized as `Date.prototype.toISOString()` (`...mmmZ`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IsoMs(pub DateTime<Utc>);

/// A RevenueCat wire date: `toISOString()` with the milliseconds removed (`...SSZ`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RcDate(pub DateTime<Utc>);

impl From<DateTime<Utc>> for IsoMs {
    fn from(value: DateTime<Utc>) -> Self {
        Self(value)
    }
}

impl From<DateTime<Utc>> for RcDate {
    fn from(value: DateTime<Utc>) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for IsoMs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_iso_ms(self.0))
    }
}

impl std::fmt::Display for RcDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_rc(self.0))
    }
}

impl Serialize for IsoMs {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        iso_ms::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for IsoMs {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        iso_ms::deserialize(deserializer).map(Self)
    }
}

impl Serialize for RcDate {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        rc::serialize(&self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for RcDate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        rc::deserialize(deserializer).map(Self)
    }
}

/// `Date.prototype.toISOString()`: `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn format_iso_ms(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// `rcDate()`: `YYYY-MM-DDTHH:MM:SSZ`, milliseconds truncated, `null` for a missing date.
pub fn format_rc(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// `dates.ts`'s `rcDate`: `null` in, `null` out; otherwise second-precision UTC.
pub fn rc_date(date: Option<DateTime<Utc>>) -> Option<String> {
    date.map(format_rc)
}

/// Parses an ISO 8601 string the way `new Date(string)` does for the forms we accept: an RFC 3339
/// timestamp (with `Z` or an offset, optional fractional seconds), or a date-only `YYYY-MM-DD`
/// (midnight UTC). The result is truncated to milliseconds like a JavaScript `Date`.
pub fn parse_iso(value: &str) -> Option<DateTime<Utc>> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return from_epoch_ms(parsed.timestamp_millis());
    }
    if let Ok(day) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return from_epoch_ms(day.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis());
    }
    None
}

/// A [`DateTime`] from Unix epoch milliseconds, or `None` when the value is outside JavaScript's
/// `Date` range (±8.64e15 ms).
pub fn from_epoch_ms(ms: i64) -> Option<DateTime<Utc>> {
    if ms.abs() > JS_MAX_TIME_MS {
        return None;
    }
    DateTime::from_timestamp_millis(ms)
}

/// A JavaScript date input, as `parseDate()` accepts it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DateInput<'a> {
    /// An already parsed date.
    Date(DateTime<Utc>),
    /// Epoch milliseconds (`new Date(number)`).
    Ms(f64),
    /// A string: all-digit epoch milliseconds, or an ISO date (`new Date(string)`).
    Str(&'a str),
}

/// `dates.ts`'s `parseDate`: empty strings and unparseable values are `None`, digit-only strings are
/// epoch milliseconds, everything else goes through [`parse_iso`].
pub fn parse_date(value: Option<DateInput<'_>>) -> Option<DateTime<Utc>> {
    match value? {
        DateInput::Date(date) => Some(date),
        DateInput::Ms(ms) => from_js_time(ms),
        DateInput::Str(raw) => {
            if raw.is_empty() {
                return None;
            }
            if raw.bytes().all(|b| b.is_ascii_digit()) {
                let ms: f64 = raw.parse().ok()?;
                from_js_time(ms)
            } else {
                parse_iso(raw)
            }
        }
    }
}

/// JavaScript's `Date` range: ±8.64e15 milliseconds.
const JS_MAX_TIME_MS: i64 = 8_640_000_000_000_000;

fn from_js_time(ms: f64) -> Option<DateTime<Utc>> {
    if !ms.is_finite() {
        return None;
    }
    // `TimeClip` truncates toward zero before the range check.
    let clipped = ms.trunc();
    if clipped.abs() > 8.64e15 {
        return None;
    }
    from_epoch_ms(clipped as i64)
}

/// `serde` helpers for a required `Date` serialized as `toISOString()`: `...mmmZ`.
pub mod iso_ms {
    use super::{format_iso_ms, parse_iso};
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S>(date: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&format_iso_ms(*date))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<DateTime<Utc>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        parse_iso(&raw)
            .ok_or_else(|| de::Error::custom(format_args!("invalid ISO 8601 date: {raw}")))
    }
}

/// `serde` helpers for an optional `Date` serialized as `toISOString()`, or JSON `null`.
pub mod iso_ms_opt {
    use super::{format_iso_ms, parse_iso};
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S>(date: &Option<DateTime<Utc>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match date {
            Some(date) => serializer.serialize_some(&format_iso_ms(*date)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Option::<String>::deserialize(deserializer)?;
        raw.map(|raw| {
            parse_iso(&raw)
                .ok_or_else(|| de::Error::custom(format_args!("invalid ISO 8601 date: {raw}")))
        })
        .transpose()
    }
}

/// `serde` helpers for a required RevenueCat wire date: `...SSZ`.
pub mod rc {
    use super::{format_rc, parse_iso};
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S>(date: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&format_rc(*date))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<DateTime<Utc>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        parse_iso(&raw).ok_or_else(|| de::Error::custom(format_args!("invalid date: {raw}")))
    }
}

/// `serde` helpers for an optional RevenueCat wire date, or JSON `null`.
pub mod rc_opt {
    use super::{format_rc, parse_iso};
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S>(date: &Option<DateTime<Utc>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match date {
            Some(date) => serializer.serialize_some(&format_rc(*date)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Option::<String>::deserialize(deserializer)?;
        raw.map(|raw| {
            parse_iso(&raw).ok_or_else(|| de::Error::custom(format_args!("invalid date: {raw}")))
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;

    fn d(value: &str) -> DateTime<Utc> {
        parse_iso(value).unwrap()
    }

    #[test]
    fn formats_javascript_to_iso_string() {
        assert_eq!(
            format_iso_ms(d("2026-01-01T00:00:00Z")),
            "2026-01-01T00:00:00.000Z"
        );
        assert_eq!(
            format_iso_ms(d("2026-01-01T00:00:00.100Z")),
            "2026-01-01T00:00:00.100Z"
        );
        assert_eq!(
            format_iso_ms(d("2026-11-30T23:59:59.999Z")),
            "2026-11-30T23:59:59.999Z"
        );
    }

    #[test]
    fn formats_revenuecat_dates_without_milliseconds() {
        assert_eq!(
            format_rc(d("2019-07-26T23:30:41.123Z")),
            "2019-07-26T23:30:41Z"
        );
        assert_eq!(
            format_rc(d("2019-07-26T23:30:41.999Z")),
            "2019-07-26T23:30:41Z"
        );
        assert_eq!(rc_date(None), None);
        assert_eq!(
            rc_date(Some(d("2019-07-26T23:30:41.123Z"))),
            Some("2019-07-26T23:30:41Z".to_owned())
        );
    }

    #[test]
    fn truncates_to_milliseconds_like_a_javascript_date() {
        let micros = DateTime::parse_from_rfc3339("2026-01-01T00:00:00.123456Z")
            .unwrap()
            .with_timezone(&Utc);
        let normalized = d("2026-01-01T00:00:00.123Z");
        assert_eq!(format_iso_ms(micros), format_iso_ms(normalized));
        assert_eq!(format_rc(micros), "2026-01-01T00:00:00Z");
    }

    #[test]
    fn parses_iso_forms() {
        assert_eq!(
            parse_iso("2026-01-01T00:00:00Z"),
            Some(d("2026-01-01T00:00:00Z"))
        );
        assert_eq!(
            parse_iso("2026-01-01T02:00:00+02:00"),
            Some(d("2026-01-01T00:00:00Z"))
        );
        assert_eq!(parse_iso("2026-01-01"), Some(d("2026-01-01T00:00:00Z")));
        assert_eq!(parse_iso("not a date"), None);
        assert_eq!(parse_iso(""), None);
    }

    #[test]
    fn parse_date_follows_dates_ts() {
        assert_eq!(parse_date(None), None);
        assert_eq!(parse_date(Some(DateInput::Str(""))), None);
        assert_eq!(
            parse_date(Some(DateInput::Str("0"))),
            Some(d("1970-01-01T00:00:00Z"))
        );
        assert_eq!(
            parse_date(Some(DateInput::Str("1767225600000"))),
            Some(d("2026-01-01T00:00:00Z"))
        );
        assert_eq!(
            parse_date(Some(DateInput::Str("2026-01-01T00:00:00Z"))),
            Some(d("2026-01-01T00:00:00Z"))
        );
        assert_eq!(parse_date(Some(DateInput::Str("nope"))), None);
        let date = d("2026-01-01T00:00:00Z");
        assert_eq!(parse_date(Some(DateInput::Date(date))), Some(date));
        assert_eq!(
            parse_date(Some(DateInput::Ms(0.0))),
            Some(d("1970-01-01T00:00:00Z"))
        );
        assert_eq!(parse_date(Some(DateInput::Ms(f64::NAN))), None);
        assert_eq!(parse_date(Some(DateInput::Ms(1e20))), None);
    }

    #[derive(Debug, PartialEq, Serialize, serde::Deserialize)]
    struct Wire {
        at: IsoMs,
        rc_at: RcDate,
        #[serde(with = "iso_ms_opt")]
        end: Option<DateTime<Utc>>,
        #[serde(with = "rc_opt")]
        seen: Option<DateTime<Utc>>,
    }

    #[test]
    fn serde_helpers_emit_javascript_formats_and_null() {
        let wire = Wire {
            at: IsoMs(d("2026-01-01T00:00:00Z")),
            rc_at: RcDate(d("2026-01-01T00:00:00.123Z")),
            end: None,
            seen: Some(d("2026-01-01T00:00:00.999Z")),
        };
        let value = serde_json::to_value(&wire).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "at": "2026-01-01T00:00:00.000Z",
                "rc_at": "2026-01-01T00:00:00Z",
                "end": null,
                "seen": "2026-01-01T00:00:00Z",
            })
        );
        // RevenueCat wire dates carry no milliseconds, so a round trip is the value truncated to the
        // second — that is the contract, not an accident of the parser.
        let back: Wire = serde_json::from_value(value).unwrap();
        assert_eq!(back.at, wire.at);
        assert_eq!(back.rc_at, RcDate(d("2026-01-01T00:00:00Z")));
        assert_eq!(back.end, None);
        assert_eq!(back.seen, Some(d("2026-01-01T00:00:00Z")));
    }

    #[test]
    fn reject_invalid_dates() {
        assert!(serde_json::from_str::<IsoMs>("\"nope\"").is_err());
        assert!(serde_json::from_str::<RcDate>("\"2026-13-01\"").is_err());
    }
}
