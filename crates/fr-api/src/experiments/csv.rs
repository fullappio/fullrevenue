//! Experiment results as CSV, ported from `packages/core/src/experiments/csv.ts` (RFC 4180, CRLF):
//! `summary` has one row per variant and metric, `daily` one row per day and variant with every
//! metric as a column. Text a spreadsheet would run as a formula gets a leading apostrophe.

use super::catalog::EXPERIMENT_METRICS;
use super::results::ExperimentResults;

/// One CSV cell: text, a number, or nothing.
pub enum Cell {
    Text(String),
    Integer(i64),
    Number(Option<f64>),
    Empty,
}

/// `String(v)` for a JavaScript number (an integral value has no fractional part).
fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e21 {
        return format!("{}", value as i64);
    }
    format!("{value}")
}

fn text_of(cell: &Cell) -> String {
    match cell {
        Cell::Text(text) => text.clone(),
        Cell::Integer(value) => value.to_string(),
        Cell::Number(Some(value)) => js_number(*value),
        Cell::Number(None) | Cell::Empty => String::new(),
    }
}

/// `csvCell`: numbers as they are; anything a spreadsheet would run as a formula gets a leading
/// apostrophe; a value with a quote, comma or newline is quoted.
pub fn csv_cell(cell: &Cell) -> String {
    let text = text_of(cell);
    if is_number(&text) {
        return text;
    }
    let safe = if leads_with_formula(&text) {
        format!("'{text}")
    } else {
        text
    };
    if safe.contains(['"', ',', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// `/^-?\d+(\.\d+)?(e-?\d+)?$/i`.
fn is_number(value: &str) -> bool {
    let rest = value.strip_prefix('-').unwrap_or(value);
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        None => (rest, None),
        Some(index) => (&rest[..index], Some(&rest[index + 1..])),
    };
    if mantissa.is_empty() {
        return false;
    }
    let mut parts = mantissa.split('.');
    let Some(whole) = parts.next() else {
        return false;
    };
    if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    if let Some(fraction) = parts.next()
        && (fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    if parts.next().is_some() {
        return false;
    }
    match exponent {
        None => true,
        Some(exponent) => {
            let digits = exponent.strip_prefix('-').unwrap_or(exponent);
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        }
    }
}

/// `/^[\s\u0000-\u001f]*[=+\-@＝＋－＠]/`.
fn leads_with_formula(value: &str) -> bool {
    let mut rest = value;
    loop {
        let Some(first) = rest.chars().next() else {
            return false;
        };
        if matches!(first, '=' | '+' | '-' | '@' | '＝' | '＋' | '－' | '＠') {
            return true;
        }
        if first.is_whitespace() || (first as u32) < 0x20 {
            rest = &rest[first.len_utf8()..];
            continue;
        }
        return false;
    }
}

fn csv(rows: &[Vec<Cell>]) -> String {
    let mut out = String::new();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(&csv_cell(cell));
        }
        out.push_str("\r\n");
    }
    out
}

/// `summaryCsv`: one row per variant and metric.
pub fn summary_csv(results: &ExperimentResults) -> String {
    let mut rows: Vec<Vec<Cell>> = vec![vec![
        Cell::Text("variant_id".to_owned()),
        Cell::Text("variant_name".to_owned()),
        Cell::Text("offering_id".to_owned()),
        Cell::Text("customers".to_owned()),
        Cell::Text("metric".to_owned()),
        Cell::Text("metric_name".to_owned()),
        Cell::Text("value".to_owned()),
        Cell::Text("numerator".to_owned()),
        Cell::Text("denominator".to_owned()),
        Cell::Text("lower_95".to_owned()),
        Cell::Text("upper_95".to_owned()),
        Cell::Text("lift".to_owned()),
        Cell::Text("lift_lower_95".to_owned()),
        Cell::Text("lift_upper_95".to_owned()),
        Cell::Text("chance_to_beat_control".to_owned()),
    ]];
    for variant in &results.variants {
        for def in &EXPERIMENT_METRICS {
            let Some(metric) = variant.metric(def.id) else {
                continue;
            };
            rows.push(vec![
                Cell::Text(variant.id.clone()),
                Cell::Text(variant.name.clone()),
                match &variant.offering_id {
                    Some(offering) => Cell::Text(offering.clone()),
                    None => Cell::Empty,
                },
                Cell::Integer(variant.customers),
                Cell::Text(def.id.to_owned()),
                Cell::Text(def.name.to_owned()),
                Cell::Number(metric.value),
                match metric.numerator {
                    Some(value) => Cell::Integer(value),
                    None => Cell::Empty,
                },
                match metric.denominator {
                    Some(value) => Cell::Integer(value),
                    None => Cell::Empty,
                },
                Cell::Number(metric.lower),
                Cell::Number(metric.upper),
                Cell::Number(metric.lift),
                Cell::Number(metric.lift_lower),
                Cell::Number(metric.lift_upper),
                Cell::Number(metric.chance_to_beat_control),
            ]);
        }
    }
    csv(&rows)
}

/// `dailyCsv`: one row per day and variant, every metric as a column.
pub fn daily_csv(results: &ExperimentResults) -> String {
    let mut header: Vec<Cell> = vec![
        Cell::Text("date".to_owned()),
        Cell::Text("variant_id".to_owned()),
        Cell::Text("variant_name".to_owned()),
    ];
    for def in &EXPERIMENT_METRICS {
        header.push(Cell::Text(def.id.to_owned()));
    }
    let mut rows = vec![header];
    for (day_index, day) in results.series.days.iter().enumerate() {
        let date = chrono::DateTime::from_timestamp_millis(*day)
            .map(|date| date.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        for variant in &results.variants {
            let mut row: Vec<Cell> = vec![
                Cell::Text(date.clone()),
                Cell::Text(variant.id.clone()),
                Cell::Text(variant.name.clone()),
            ];
            for (metric_index, def) in EXPERIMENT_METRICS.iter().enumerate() {
                let value = results
                    .series
                    .values
                    .get(metric_index)
                    .and_then(|(id, _)| {
                        (*id == def.id).then_some(&results.series.values[metric_index].1)
                    })
                    .and_then(|variants| variants.iter().find(|(id, _)| id == &variant.id))
                    .and_then(|(_, values)| values.get(day_index))
                    .copied()
                    .flatten();
                row.push(Cell::Number(value));
            }
            rows.push(row);
        }
    }
    csv(&rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_match_the_typescript() {
        assert_eq!(csv_cell(&Cell::Text("plain".to_owned())), "plain");
        assert_eq!(csv_cell(&Cell::Integer(1_204)), "1204");
        assert_eq!(csv_cell(&Cell::Number(Some(0.123456))), "0.123456");
        assert_eq!(csv_cell(&Cell::Number(Some(100.0))), "100");
        assert_eq!(csv_cell(&Cell::Number(None)), "");
        assert_eq!(csv_cell(&Cell::Text("a,b".to_owned())), "\"a,b\"");
        assert_eq!(
            csv_cell(&Cell::Text("say \"hi\"".to_owned())),
            "\"say \"\"hi\"\"\""
        );
        assert_eq!(csv_cell(&Cell::Text("=SUM(A1)".to_owned())), "'=SUM(A1)");
        assert_eq!(csv_cell(&Cell::Text(" =SUM(A1)".to_owned())), "' =SUM(A1)");
        assert_eq!(csv_cell(&Cell::Text("-1,000".to_owned())), "\"'-1,000\"");
        assert_eq!(csv_cell(&Cell::Text("@x".to_owned())), "'@x");
        assert_eq!(
            csv_cell(&Cell::Text("line\nbreak".to_owned())),
            "\"line\nbreak\""
        );
        // A number written as text is a number: no apostrophe, no quoting.
        assert_eq!(csv_cell(&Cell::Text("-12.5e-3".to_owned())), "-12.5e-3");
    }
}
