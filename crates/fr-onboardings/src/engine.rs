//! Pure runtime helpers: conditional screen branching, answer-to-attribute extraction,
//! paywall custom variable mapping, and funnel drop-off analytics.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Evaluates the next screen id given the onboarding document, the current screen id, and the
/// user's collected answers.
///
/// Rules:
/// 1. Matching transitions from `current_screen_id` are evaluated in ascending `priority` order
///    (default priority 0, ties broken by array order). The first transition whose condition
///    evaluates to `true` wins.
/// 2. If no transition matches, falls back to the next screen in `screens[]` order.
/// 3. If `current_screen_id` is the last screen and no transition matches, returns `None`
///    (onboarding finished -> execute `exit_action`).
pub fn evaluate_next_screen(
    doc: &Value,
    current_screen_id: &str,
    answers: &BTreeMap<String, Value>,
) -> Option<String> {
    let screens = doc.get("screens")?.as_array()?;
    let screen_ids: Vec<&str> = screens
        .iter()
        .filter_map(|s| s.get("id").and_then(Value::as_str))
        .collect();
    let current_idx = screen_ids.iter().position(|&id| id == current_screen_id)?;

    if let Some(transitions) = doc.get("transitions").and_then(Value::as_array) {
        let mut matching: Vec<(i64, usize, &Value)> = transitions
            .iter()
            .enumerate()
            .filter(|(_, tr)| {
                tr.get("from_screen_id").and_then(Value::as_str) == Some(current_screen_id)
            })
            .map(|(idx, tr)| {
                let prio = tr.get("priority").and_then(Value::as_i64).unwrap_or(0);
                (prio, idx, tr)
            })
            .collect();
        matching.sort_by_key(|(prio, idx, _)| (*prio, *idx));
        for (_, _, tr) in matching {
            let cond_ok = match tr.get("condition") {
                None | Some(Value::Null) => true,
                Some(cond) => eval_condition(cond, answers),
            };
            if cond_ok
                && let Some(to) = tr.get("to_screen_id").and_then(Value::as_str)
                && screen_ids.contains(&to)
            {
                return Some(to.to_owned());
            }
        }
    }

    screen_ids.get(current_idx + 1).map(|&id| id.to_owned())
}

fn eval_condition(cond: &Value, answers: &BTreeMap<String, Value>) -> bool {
    let op = cond.get("op").and_then(Value::as_str).unwrap_or("always");
    if op == "always" {
        return true;
    }
    let Some(key) = cond.get("answer_key").and_then(Value::as_str) else {
        return false;
    };
    let actual = answers.get(key);
    let expected = cond.get("value");
    match op {
        "exists" => actual.is_some_and(|v| !v.is_null() && v.as_str() != Some("")),
        "eq" => actual.zip(expected).is_some_and(|(a, b)| a == b),
        "neq" => actual.zip(expected).is_some_and(|(a, b)| a != b),
        "in" => match (actual, expected.and_then(Value::as_array)) {
            (Some(a), Some(list)) => list.iter().any(|item| item == a),
            _ => false,
        },
        "contains" => match (actual, expected) {
            (Some(Value::Array(arr)), Some(exp)) => arr.iter().any(|item| item == exp),
            (Some(Value::String(s)), Some(Value::String(sub))) => s.contains(sub.as_str()),
            _ => false,
        },
        "gt" => actual
            .and_then(Value::as_f64)
            .zip(expected.and_then(Value::as_f64))
            .is_some_and(|(a, b)| a > b),
        "lt" => actual
            .and_then(Value::as_f64)
            .zip(expected.and_then(Value::as_f64))
            .is_some_and(|(a, b)| a < b),
        _ => false,
    }
}

/// Extracts subscriber attributes (`attribute_key -> string value`) from the user's onboarding
/// answers according to the `attribute_key` declarations on screens and blocks.
pub fn extract_subscriber_attributes(
    doc: &Value,
    answers: &BTreeMap<String, Value>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(screens) = doc.get("screens").and_then(Value::as_array) else {
        return out;
    };
    for screen in screens {
        collect_mapping(screen, answers, &mut out);
        if let Some(blocks) = screen.get("blocks").and_then(Value::as_array) {
            for block in blocks {
                collect_mapping(block, answers, &mut out);
            }
        }
    }
    out
}

fn collect_mapping(
    node: &Value,
    answers: &BTreeMap<String, Value>,
    out: &mut BTreeMap<String, String>,
) {
    let Some(attr_key) = node
        .get("attribute_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.starts_with('$'))
    else {
        return;
    };
    let answer_key = node
        .get("answer_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(attr_key);
    if let Some(val) = answers.get(answer_key)
        && let Some(formatted) = value_to_string(val)
    {
        out.insert(attr_key.to_owned(), formatted);
    }
}

/// Formats answers into `customVariables` suitable for RevenueCatUI / FullRevenue Paywall V2
/// text substitution (`{{ custom.<key> }}`).
pub fn extract_paywall_variables(answers: &BTreeMap<String, Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in answers {
        if let Some(s) = value_to_string(v) {
            out.insert(k.clone(), s);
        }
    }
    out
}

fn value_to_string(val: &Value) -> Option<String> {
    match val {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().filter_map(value_to_string).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(","))
            }
        }
        Value::Object(_) => serde_json::to_string(val).ok(),
    }
}

/// One event row fed into [`compute_funnel_report`].
#[derive(Debug, Clone)]
pub struct FunnelEventInput {
    pub session_id: String,
    pub event_type: String,
    pub screen_id: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenFunnelMetric {
    pub screen_id: String,
    pub views: u64,
    pub drop_off_rate: f64,
    pub completion_rate_from_start: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnswerDistribution {
    pub answer_key: String,
    pub counts: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnboardingFunnelReport {
    pub started: u64,
    pub completed: u64,
    pub dismissed: u64,
    pub paywall_opened: u64,
    pub converted: u64,
    pub completion_rate: f64,
    pub conversion_rate: f64,
    pub screens: Vec<ScreenFunnelMetric>,
    pub answers: Vec<AnswerDistribution>,
}

/// Computes screen-by-screen drop-off and answer distributions from raw onboarding events.
pub fn compute_funnel_report(
    doc: Option<&Value>,
    events: &[FunnelEventInput],
) -> OnboardingFunnelReport {
    let mut started_sessions = BTreeSet::new();
    let mut completed_sessions = BTreeSet::new();
    let mut dismissed_sessions = BTreeSet::new();
    let mut paywall_sessions = BTreeSet::new();
    let mut converted_sessions = BTreeSet::new();
    let mut screen_sessions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut answer_counts: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();

    for ev in events {
        match ev.event_type.as_str() {
            "started" => {
                started_sessions.insert(ev.session_id.clone());
            }
            "screen_viewed" => {
                started_sessions.insert(ev.session_id.clone());
                if let Some(sid) = &ev.screen_id {
                    screen_sessions
                        .entry(sid.clone())
                        .or_default()
                        .insert(ev.session_id.clone());
                }
            }
            "answer_submitted" => {
                if let Some(obj) = ev.payload.as_object() {
                    if let (Some(k), Some(v)) = (
                        obj.get("answer_key").and_then(Value::as_str),
                        obj.get("value"),
                    ) {
                        if let Some(s) = value_to_string(v) {
                            *answer_counts
                                .entry(k.to_owned())
                                .or_default()
                                .entry(s)
                                .or_insert(0) += 1;
                        }
                    } else if let Some(answers) = obj.get("answers").and_then(Value::as_object) {
                        for (k, v) in answers {
                            if let Some(s) = value_to_string(v) {
                                *answer_counts
                                    .entry(k.clone())
                                    .or_default()
                                    .entry(s)
                                    .or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
            "completed" => {
                started_sessions.insert(ev.session_id.clone());
                completed_sessions.insert(ev.session_id.clone());
            }
            "dismissed" => {
                started_sessions.insert(ev.session_id.clone());
                dismissed_sessions.insert(ev.session_id.clone());
            }
            "paywall_opened" => {
                started_sessions.insert(ev.session_id.clone());
                paywall_sessions.insert(ev.session_id.clone());
            }
            "converted" => {
                started_sessions.insert(ev.session_id.clone());
                converted_sessions.insert(ev.session_id.clone());
            }
            _ => {}
        }
    }

    // Preserve document screen order, plus any extra screen IDs present in events.
    let mut ordered_screens: Vec<String> = doc
        .and_then(|d| d.get("screens"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    for sid in screen_sessions.keys() {
        if !ordered_screens.contains(sid) {
            ordered_screens.push(sid.clone());
        }
    }

    let started = started_sessions.len() as u64;
    let completed = completed_sessions.len() as u64;
    let dismissed = dismissed_sessions.len() as u64;
    let paywall_opened = paywall_sessions.len() as u64;
    let converted = converted_sessions.len() as u64;

    let mut screen_metrics = Vec::with_capacity(ordered_screens.len());
    let mut prev_views = started;
    for sid in ordered_screens {
        let views = screen_sessions
            .get(&sid)
            .map(|s| s.len() as u64)
            .unwrap_or(0);
        let drop_off_rate = if prev_views == 0 {
            0.0
        } else {
            ((prev_views.saturating_sub(views)) as f64) / (prev_views as f64)
        };
        let from_start = if started == 0 {
            0.0
        } else {
            (views as f64) / (started as f64)
        };
        screen_metrics.push(ScreenFunnelMetric {
            screen_id: sid,
            views,
            drop_off_rate,
            completion_rate_from_start: from_start,
        });
        prev_views = views;
    }

    let answers = answer_counts
        .into_iter()
        .map(|(answer_key, counts)| AnswerDistribution { answer_key, counts })
        .collect();

    OnboardingFunnelReport {
        started,
        completed,
        dismissed,
        paywall_opened,
        converted,
        completion_rate: if started == 0 {
            0.0
        } else {
            completed as f64 / started as f64
        },
        conversion_rate: if started == 0 {
            0.0
        } else {
            converted as f64 / started as f64
        },
        screens: screen_metrics,
        answers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conditional_branching_picks_matching_transition_then_falls_back() {
        let doc = json!({
            "version": 1,
            "default_locale": "en_US",
            "localizations": { "en_US": {} },
            "screens": [
                { "id": "welcome", "kind": "welcome", "blocks": [] },
                { "id": "goal", "kind": "quiz", "answer_key": "goal", "attribute_key": "onboarding_goal", "blocks": [] },
                { "id": "sleep_tips", "kind": "info", "blocks": [] },
                { "id": "general_tips", "kind": "info", "blocks": [] },
                { "id": "loader", "kind": "loader", "blocks": [] }
            ],
            "transitions": [
                {
                    "from_screen_id": "goal",
                    "to_screen_id": "sleep_tips",
                    "priority": 1,
                    "condition": { "op": "eq", "answer_key": "goal", "value": "sleep" }
                },
                {
                    "from_screen_id": "goal",
                    "to_screen_id": "general_tips",
                    "priority": 2,
                    "condition": { "op": "always" }
                },
                {
                    "from_screen_id": "sleep_tips",
                    "to_screen_id": "loader",
                    "condition": { "op": "always" }
                }
            ]
        });

        let mut answers = BTreeMap::new();
        answers.insert("goal".into(), json!("sleep"));
        assert_eq!(
            evaluate_next_screen(&doc, "goal", &answers).as_deref(),
            Some("sleep_tips")
        );
        assert_eq!(
            evaluate_next_screen(&doc, "sleep_tips", &answers).as_deref(),
            Some("loader")
        );
        assert_eq!(evaluate_next_screen(&doc, "loader", &answers), None);

        answers.insert("goal".into(), json!("focus"));
        assert_eq!(
            evaluate_next_screen(&doc, "goal", &answers).as_deref(),
            Some("general_tips")
        );

        let attrs = extract_subscriber_attributes(&doc, &answers);
        assert_eq!(
            attrs.get("onboarding_goal").map(String::as_str),
            Some("focus")
        );
    }

    #[test]
    fn funnel_report_computes_drop_off_and_answers() {
        let doc = json!({
            "screens": [
                { "id": "s1" },
                { "id": "s2" }
            ]
        });
        let events = vec![
            FunnelEventInput {
                session_id: "u1".into(),
                event_type: "screen_viewed".into(),
                screen_id: Some("s1".into()),
                payload: json!({}),
            },
            FunnelEventInput {
                session_id: "u2".into(),
                event_type: "screen_viewed".into(),
                screen_id: Some("s1".into()),
                payload: json!({}),
            },
            FunnelEventInput {
                session_id: "u1".into(),
                event_type: "screen_viewed".into(),
                screen_id: Some("s2".into()),
                payload: json!({}),
            },
            FunnelEventInput {
                session_id: "u1".into(),
                event_type: "answer_submitted".into(),
                screen_id: Some("s1".into()),
                payload: json!({ "answer_key": "goal", "value": "sleep" }),
            },
            FunnelEventInput {
                session_id: "u1".into(),
                event_type: "completed".into(),
                screen_id: None,
                payload: json!({}),
            },
            FunnelEventInput {
                session_id: "u1".into(),
                event_type: "converted".into(),
                screen_id: None,
                payload: json!({}),
            },
        ];
        let report = compute_funnel_report(Some(&doc), &events);
        assert_eq!(report.started, 2);
        assert_eq!(report.completed, 1);
        assert_eq!(report.converted, 1);
        assert_eq!(report.screens.len(), 2);
        assert_eq!(report.screens[0].views, 2);
        assert_eq!(report.screens[1].views, 1);
        assert!((report.screens[1].drop_off_rate - 0.5).abs() < 1e-6);
        assert_eq!(report.answers[0].answer_key, "goal");
        assert_eq!(report.answers[0].counts.get("sleep"), Some(&1));
    }
}
