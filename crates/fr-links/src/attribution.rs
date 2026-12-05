//! Privacy-preserving fingerprinting, deterministic-first deferred deep link matching,
//! and RevenueCat/FullRevenue reserved attribute mapping.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How a deep link resolution matched a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchType {
    Direct,
    PlayReferrer,
    Clipboard,
    Probabilistic,
}

impl MatchType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::PlayReferrer => "play_referrer",
            Self::Clipboard => "clipboard",
            Self::Probabilistic => "probabilistic",
        }
    }
}

/// Signals sent by the mobile SDK on first launch or link open.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceSignals {
    pub ip: Option<String>,
    pub platform: Option<String>,
    pub os_version: Option<String>,
    pub language: Option<String>,
    pub timezone: Option<String>,
}

/// Candidate click loaded from storage for deferred matching.
#[derive(Debug, Clone)]
pub struct ClickCandidate {
    pub click_id: String,
    pub deep_link_id: String,
    pub fingerprint_hash: Option<String>,
    pub platform: Option<String>,
    pub clicked_at: DateTime<Utc>,
}

/// Winning deferred match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchResult {
    pub click_id: String,
    pub deep_link_id: String,
    pub match_type: MatchType,
}

/// Produces a non-reversible SHA-256 hash of an IP address scoped to a project.
/// IPv6 addresses are truncated to `/64` before hashing for privacy.
pub fn hash_ip(project_id: &str, ip: &str) -> String {
    let norm = normalize_ip(ip);
    sha256_hex(&format!("ip:{project_id}:{norm}"))
}

/// Produces a short-lived privacy-preserving device fingerprint hash used only when
/// deterministic matching (Play Install Referrer / clipboard) is unavailable AND the project
/// explicitly enables probabilistic matching.
pub fn fingerprint_hash(project_id: &str, signals: &DeviceSignals) -> Option<String> {
    let ip = signals
        .ip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let norm_ip = normalize_ip(ip);
    let platform = signals
        .platform
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let os_major = signals
        .os_version
        .as_deref()
        .and_then(|v| v.trim().split('.').next())
        .unwrap_or("")
        .to_ascii_lowercase();
    let lang = signals
        .language
        .as_deref()
        .and_then(|v| v.trim().split(['-', '_']).next())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tz = signals
        .timezone
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Some(sha256_hex(&format!(
        "fp:{project_id}:{norm_ip}:{platform}:{os_major}:{lang}:{tz}"
    )))
}

/// Deterministic-first deferred matching:
/// 1. `play_click_id` (from Google Play Install Referrer) -> [`MatchType::PlayReferrer`]
/// 2. `clipboard_click_id` (opt-in iOS token) -> [`MatchType::Clipboard`]
/// 3. Most recent click with matching `fingerprint_hash` inside `window_minutes` (only when
///    `probabilistic_enabled && consent_enabled`) -> [`MatchType::Probabilistic`].
#[allow(clippy::too_many_arguments)]
pub fn match_deferred_click(
    candidates: &[ClickCandidate],
    play_click_id: Option<&str>,
    clipboard_click_id: Option<&str>,
    device_fingerprint: Option<&str>,
    probabilistic_enabled: bool,
    consent_enabled: bool,
    now: DateTime<Utc>,
    window_minutes: i64,
) -> Option<MatchResult> {
    if let Some(cid) = play_click_id.filter(|s| !s.is_empty())
        && let Some(hit) = candidates.iter().find(|c| c.click_id == cid)
    {
        return Some(MatchResult {
            click_id: hit.click_id.clone(),
            deep_link_id: hit.deep_link_id.clone(),
            match_type: MatchType::PlayReferrer,
        });
    }
    if let Some(cid) = clipboard_click_id.filter(|s| !s.is_empty())
        && let Some(hit) = candidates.iter().find(|c| c.click_id == cid)
    {
        return Some(MatchResult {
            click_id: hit.click_id.clone(),
            deep_link_id: hit.deep_link_id.clone(),
            match_type: MatchType::Clipboard,
        });
    }
    if !probabilistic_enabled || !consent_enabled {
        return None;
    }
    let fp = device_fingerprint.filter(|s| !s.is_empty())?;
    let window_secs = window_minutes.clamp(5, 1440) * 60;
    candidates
        .iter()
        .filter(|c| c.fingerprint_hash.as_deref() == Some(fp))
        .filter(|c| {
            let age = (now - c.clicked_at).num_seconds();
            (0..=window_secs).contains(&age)
        })
        .max_by_key(|c| c.clicked_at)
        .map(|hit| MatchResult {
            click_id: hit.click_id.clone(),
            deep_link_id: hit.deep_link_id.clone(),
            match_type: MatchType::Probabilistic,
        })
}

/// Builds the reserved FullRevenue/RevenueCat subscriber attributes to attach when a deep link
/// attributes a customer, connecting clicks directly to verified revenue reports.
#[allow(clippy::too_many_arguments)]
pub fn attribution_attributes(
    deep_link_id: &str,
    slug: &str,
    utm_source: Option<&str>,
    utm_medium: Option<&str>,
    utm_campaign: Option<&str>,
    utm_term: Option<&str>,
    utm_content: Option<&str>,
    referrer_app_user_id: Option<&str>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    out.insert("$deepLinkId".to_owned(), deep_link_id.to_owned());
    out.insert("$deepLinkSlug".to_owned(), slug.to_owned());
    if let Some(v) = utm_source.filter(|s| !s.is_empty()) {
        out.insert("$mediaSource".to_owned(), v.to_owned());
    }
    if let Some(v) = utm_campaign.filter(|s| !s.is_empty()) {
        out.insert("$campaign".to_owned(), v.to_owned());
    }
    if let Some(v) = utm_medium.filter(|s| !s.is_empty()) {
        out.insert("$adGroup".to_owned(), v.to_owned());
    }
    if let Some(v) = utm_term.filter(|s| !s.is_empty()) {
        out.insert("$keyword".to_owned(), v.to_owned());
    }
    if let Some(v) = utm_content.filter(|s| !s.is_empty()) {
        out.insert("$creative".to_owned(), v.to_owned());
    }
    if let Some(v) = referrer_app_user_id.filter(|s| !s.is_empty()) {
        out.insert("$referrerUserId".to_owned(), v.to_owned());
    }
    out
}

fn normalize_ip(ip: &str) -> String {
    let trimmed = ip.trim();
    if trimmed.contains(':') {
        // Keep the first 4 groups (/64 prefix) for IPv6 privacy.
        trimmed.split(':').take(4).collect::<Vec<_>>().join(":")
    } else {
        trimmed.to_owned()
    }
}

fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn prefers_deterministic_play_referrer_over_probabilistic() {
        let now = Utc::now();
        let signals = DeviceSignals {
            ip: Some("203.0.113.10".into()),
            platform: Some("android".into()),
            os_version: Some("15.1".into()),
            language: Some("fr-FR".into()),
            timezone: Some("Europe/Paris".into()),
        };
        let fp = fingerprint_hash("proj_1", &signals).unwrap();
        let candidates = vec![
            ClickCandidate {
                click_id: "clk_prob".into(),
                deep_link_id: "lnk_prob".into(),
                fingerprint_hash: Some(fp.clone()),
                platform: Some("android".into()),
                clicked_at: now - Duration::minutes(2),
            },
            ClickCandidate {
                click_id: "clk_det".into(),
                deep_link_id: "lnk_det".into(),
                fingerprint_hash: None,
                platform: Some("android".into()),
                clicked_at: now - Duration::minutes(5),
            },
        ];

        let det = match_deferred_click(
            &candidates,
            Some("clk_det"),
            None,
            Some(&fp),
            true,
            true,
            now,
            30,
        )
        .unwrap();
        assert_eq!(det.match_type, MatchType::PlayReferrer);
        assert_eq!(det.deep_link_id, "lnk_det");

        // Without consent, probabilistic matching is suppressed.
        let blocked =
            match_deferred_click(&candidates, None, None, Some(&fp), true, false, now, 30);
        assert!(blocked.is_none());

        // With consent, probabilistic matches within window.
        let prob =
            match_deferred_click(&candidates, None, None, Some(&fp), true, true, now, 30).unwrap();
        assert_eq!(prob.match_type, MatchType::Probabilistic);
        assert_eq!(prob.deep_link_id, "lnk_prob");
    }
}
