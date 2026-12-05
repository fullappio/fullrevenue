//! The local hour in an IANA time zone, from the zone's current POSIX TZ rule ([`super::zones`]).
//!
//! The TypeScript asks `Intl.DateTimeFormat` for the hour and weekday "now"; only the current rule
//! matters for that, so this module keeps one rule per zone (`EST5EDT,M3.2.0,M11.1.0`) and
//! evaluates it, instead of embedding every historical transition. Rules use the POSIX format
//! (`std offset [dst [offset] [,start[/time],end[/time]]]`, offsets west of Greenwich positive,
//! dates as `Mm.w.d`, `Jn` or `n`), including the tzdata extensions: hours beyond ±24 in the
//! transition time and a DST that is behind standard time (Europe/Dublin).

use chrono::{Datelike, NaiveDate};

use super::zones::ZONES;

const DAY: i64 = 86_400;

/// When DST starts or ends in a year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Date {
    /// `Mm.w.d`: day `d` (0 = Sunday) of week `w` (5 = last) of month `m`.
    Month { month: u32, week: u32, weekday: u32 },
    /// `Jn`: day 1–365, February 29 never counted.
    Julian(u32),
    /// `n`: day 0–365, February 29 counted.
    Zero(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Transition {
    date: Date,
    /// Seconds after local midnight (may be negative or beyond a day).
    time: i64,
}

/// A parsed POSIX TZ rule; offsets are seconds east of UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rule {
    std: i64,
    dst: Option<(i64, Transition, Transition)>,
}

/// The offset (seconds east of UTC) in `zone` at the Unix time `at` (seconds); `None` for a name
/// the table does not know.
pub(super) fn offset_at(zone: &str, at: i64) -> Option<i64> {
    let index = ZONES.binary_search_by(|(name, _)| name.cmp(&zone)).ok()?;
    Some(parse(ZONES[index].1)?.offset_at(at))
}

impl Rule {
    fn offset_at(&self, at: i64) -> i64 {
        let Some((dst, start, end)) = self.dst else {
            return self.std;
        };
        // The year as standard time sees it; the transitions are computed in that year.
        let year = chrono::DateTime::from_timestamp(at + self.std, 0)
            .map(|local| local.year())
            .unwrap_or(1970);
        // A start is written in standard time, an end in daylight time.
        let starts = day_of(year, start.date) * DAY + start.time - self.std;
        let ends = day_of(year, end.date) * DAY + end.time - dst;
        let in_dst = if starts < ends {
            starts <= at && at < ends
        } else {
            !(ends <= at && at < starts)
        };
        if in_dst { dst } else { self.std }
    }
}

/// Days from 1970-01-01 to the transition date in `year`.
fn day_of(year: i32, date: Date) -> i64 {
    let epoch = |date: NaiveDate| {
        date.signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default())
            .num_days()
    };
    let jan1 = NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or_default();
    match date {
        Date::Zero(n) => epoch(jan1) + i64::from(n),
        Date::Julian(n) => {
            let leap = NaiveDate::from_ymd_opt(year, 2, 29).is_some();
            let n = i64::from(n);
            epoch(jan1) + n - 1 + i64::from(leap && n >= 60)
        }
        Date::Month {
            month,
            week,
            weekday,
        } => {
            let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(jan1);
            let shift = (i64::from(weekday) - i64::from(first.weekday().num_days_from_sunday()))
                .rem_euclid(7);
            let mut day = 1 + shift + 7 * (i64::from(week) - 1);
            let length = days_in_month(year, month);
            while day > length {
                day -= 7;
            }
            epoch(first) + day - 1
        }
    }
}

fn days_in_month(year: i32, month: u32) -> i64 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next = NaiveDate::from_ymd_opt(next_year, next_month, 1).unwrap_or_default();
    let this = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    next.signed_duration_since(this).num_days()
}

/// Parse a POSIX TZ rule; `None` when it is malformed.
pub(super) fn parse(rule: &str) -> Option<Rule> {
    let mut rest = rule;
    name(&mut rest)?;
    let std = -hms(&mut rest)?;
    if rest.is_empty() {
        return Some(Rule { std, dst: None });
    }
    name(&mut rest)?;
    let dst = if rest.starts_with(',') || rest.is_empty() {
        std + 3600
    } else {
        -hms(&mut rest)?
    };
    // A DST name without dates uses the US rules POSIX defaults to.
    let (start, end) = if rest.is_empty() {
        (
            Transition {
                date: Date::Month {
                    month: 3,
                    week: 2,
                    weekday: 0,
                },
                time: 7200,
            },
            Transition {
                date: Date::Month {
                    month: 11,
                    week: 1,
                    weekday: 0,
                },
                time: 7200,
            },
        )
    } else {
        rest = rest.strip_prefix(',')?;
        let start = transition(&mut rest)?;
        rest = rest.strip_prefix(',')?;
        let end = transition(&mut rest)?;
        if !rest.is_empty() {
            return None;
        }
        (start, end)
    };
    Some(Rule {
        std,
        dst: Some((dst, start, end)),
    })
}

/// A zone abbreviation: letters, or anything inside `<…>`.
fn name(rest: &mut &str) -> Option<()> {
    if let Some(quoted) = rest.strip_prefix('<') {
        let close = quoted.find('>')?;
        *rest = &quoted[close + 1..];
        return Some(());
    }
    let length = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    if length < 3 {
        return None;
    }
    *rest = &rest[length..];
    Some(())
}

/// `[+-]hh[:mm[:ss]]` as signed seconds.
fn hms(rest: &mut &str) -> Option<i64> {
    let sign = match rest.as_bytes().first()? {
        b'-' => {
            *rest = &rest[1..];
            -1
        }
        b'+' => {
            *rest = &rest[1..];
            1
        }
        _ => 1,
    };
    let mut total = 0;
    for (index, scale) in [3600, 60, 1].into_iter().enumerate() {
        if index > 0 {
            match rest.strip_prefix(':') {
                Some(after) => *rest = after,
                None => break,
            }
        }
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if digits == 0 {
            return None;
        }
        total += rest[..digits].parse::<i64>().ok()? * scale;
        *rest = &rest[digits..];
    }
    Some(sign * total)
}

/// `date[/time]`; the time defaults to 02:00.
fn transition(rest: &mut &str) -> Option<Transition> {
    let date = if let Some(after) = rest.strip_prefix('M') {
        *rest = after;
        let month = number(rest)?;
        *rest = rest.strip_prefix('.')?;
        let week = number(rest)?;
        *rest = rest.strip_prefix('.')?;
        let weekday = number(rest)?;
        if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
            return None;
        }
        Date::Month {
            month,
            week,
            weekday,
        }
    } else if let Some(after) = rest.strip_prefix('J') {
        *rest = after;
        let day = number(rest)?;
        if !(1..=365).contains(&day) {
            return None;
        }
        Date::Julian(day)
    } else {
        let day = number(rest)?;
        if day > 365 {
            return None;
        }
        Date::Zero(day)
    };
    let time = match rest.strip_prefix('/') {
        Some(after) => {
            *rest = after;
            hms(rest)?
        }
        None => 7200,
    };
    Some(Transition { date, time })
}

fn number(rest: &mut &str) -> Option<u32> {
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let value = rest[..digits].parse().ok()?;
    *rest = &rest[digits..];
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(iso: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(iso)
            .expect("valid instant")
            .timestamp()
    }

    #[test]
    fn every_rule_in_the_table_parses_and_the_names_are_sorted() {
        for (zone, rule) in ZONES {
            assert!(parse(rule).is_some(), "{zone}: {rule}");
        }
        assert!(ZONES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(ZONES.len() > 500, "links are included");
    }

    #[test]
    fn new_york_switches_on_the_second_sunday_of_march_and_the_first_of_november() {
        let off = |iso| offset_at("America/New_York", at(iso));
        assert_eq!(off("2026-03-08T06:59:59Z"), Some(-5 * 3600));
        assert_eq!(off("2026-03-08T07:00:00Z"), Some(-4 * 3600));
        assert_eq!(off("2026-11-01T05:59:59Z"), Some(-4 * 3600));
        assert_eq!(off("2026-11-01T06:00:00Z"), Some(-5 * 3600));
        assert_eq!(off("2026-01-15T12:00:00Z"), Some(-5 * 3600));
    }

    #[test]
    fn southern_and_negative_dst_and_odd_offsets() {
        // Sydney: DST from the first Sunday of October to the first Sunday of April.
        assert_eq!(
            offset_at("Australia/Sydney", at("2026-01-10T00:00:00Z")),
            Some(11 * 3600)
        );
        assert_eq!(
            offset_at("Australia/Sydney", at("2026-07-10T00:00:00Z")),
            Some(10 * 3600)
        );
        // Dublin's winter time is the "daylight" one, behind standard time.
        assert_eq!(
            offset_at("Europe/Dublin", at("2026-01-10T00:00:00Z")),
            Some(0)
        );
        assert_eq!(
            offset_at("Europe/Dublin", at("2026-07-10T00:00:00Z")),
            Some(3600)
        );
        // London switches at 01:00 UTC on the last Sunday of March.
        assert_eq!(
            offset_at("Europe/London", at("2026-03-29T00:59:59Z")),
            Some(0)
        );
        assert_eq!(
            offset_at("Europe/London", at("2026-03-29T01:00:00Z")),
            Some(3600)
        );
        assert_eq!(
            offset_at("Asia/Kolkata", at("2026-07-10T00:00:00Z")),
            Some(19_800)
        );
        assert_eq!(
            offset_at("Asia/Calcutta", at("2026-07-10T00:00:00Z")),
            Some(19_800)
        );
        assert_eq!(
            offset_at("Australia/Lord_Howe", at("2026-01-10T00:00:00Z")),
            Some(11 * 3600)
        );
        assert_eq!(
            offset_at("Etc/GMT+5", at("2026-01-10T00:00:00Z")),
            Some(-5 * 3600)
        );
        assert_eq!(offset_at("Not/AZone", 0), None);
    }

    #[test]
    fn julian_and_zero_based_dates() {
        let rule = parse("AAA3BBB,J60/0,300").expect("valid rule");
        // J60 is March 1 in every year; day 300 (zero-based) is October 27 in 2024 (leap year).
        let year = 2024;
        assert_eq!(
            day_of(year, Date::Julian(60)),
            NaiveDate::from_ymd_opt(2024, 3, 1)
                .unwrap()
                .signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
                .num_days()
        );
        assert_eq!(
            day_of(year, Date::Zero(300)),
            NaiveDate::from_ymd_opt(2024, 10, 27)
                .unwrap()
                .signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
                .num_days()
        );
        assert_eq!(rule.offset_at(at("2024-06-01T00:00:00Z")), -2 * 3600);
        assert_eq!(rule.offset_at(at("2024-12-01T00:00:00Z")), -3 * 3600);
    }
}
