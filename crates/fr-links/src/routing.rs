//! Edge link routing helpers: User-Agent classification, Google Play Install Referrer encoding,
//! OpenGraph crawler HTML, and desktop/smart interstitial pages.

use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAgentKind {
    SocialBot,
    Ios,
    Android,
    Desktop,
    Other,
}

impl UserAgentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SocialBot => "social_bot",
            Self::Ios => "ios",
            Self::Android => "android",
            Self::Desktop => "desktop",
            Self::Other => "other",
        }
    }
}

/// Classifies an HTTP `User-Agent` header for link routing and analytics.
pub fn classify_user_agent(ua: &str) -> UserAgentKind {
    let low = ua.to_ascii_lowercase();
    const BOTS: [&str; 13] = [
        "facebookexternalhit",
        "facebot",
        "twitterbot",
        "slackbot",
        "whatsapp",
        "telegrambot",
        "discordbot",
        "linkedinbot",
        "applebot",
        "imessage",
        "pinterest",
        "skypeuripreview",
        "embedly",
    ];
    if BOTS.iter().any(|b| low.contains(b)) {
        return UserAgentKind::SocialBot;
    }
    if low.contains("iphone") || low.contains("ipad") || low.contains("ipod") {
        return UserAgentKind::Ios;
    }
    if low.contains("android") {
        return UserAgentKind::Android;
    }
    if low.contains("macintosh")
        || low.contains("windows nt")
        || (low.contains("linux") && !low.contains("android"))
    {
        return UserAgentKind::Desktop;
    }
    UserAgentKind::Other
}

/// Appends deterministic `referrer=fr_click_id%3D<click_id>` (plus optional UTM tags) to a
/// Google Play Store URL so Android's `InstallReferrerClient` receives the exact click ID.
pub fn build_play_store_referrer_url(
    base_play_url: &str,
    click_id: &str,
    utm_source: Option<&str>,
    utm_medium: Option<&str>,
    utm_campaign: Option<&str>,
) -> String {
    let Ok(mut url) = Url::parse(base_play_url) else {
        return base_play_url.to_owned();
    };
    let is_play = url
        .host_str()
        .is_some_and(|h| h == "play.google.com" || h.ends_with(".play.google.com"));
    if !is_play {
        return base_play_url.to_owned();
    }
    let mut ref_pairs: Vec<(&str, &str)> = vec![("fr_click_id", click_id)];
    if let Some(v) = utm_source.filter(|s| !s.is_empty()) {
        ref_pairs.push(("utm_source", v));
    }
    if let Some(v) = utm_medium.filter(|s| !s.is_empty()) {
        ref_pairs.push(("utm_medium", v));
    }
    if let Some(v) = utm_campaign.filter(|s| !s.is_empty()) {
        ref_pairs.push(("utm_campaign", v));
    }
    let referrer_val: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(ref_pairs)
        .finish();
    // Replace any existing `referrer` query parameter cleanly.
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "referrer")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut qp = url.query_pairs_mut();
        qp.clear();
        for (k, v) in existing {
            qp.append_pair(&k, &v);
        }
        qp.append_pair("referrer", &referrer_val);
    }
    url.to_string()
}

/// Extracts `fr_click_id` from a raw Google Play Install Referrer query string.
pub fn extract_click_id_from_referrer(referrer: &str) -> Option<String> {
    url::form_urlencoded::parse(referrer.as_bytes())
        .find(|(k, _)| k == "fr_click_id")
        .map(|(_, v)| v.into_owned())
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, Default)]
pub struct OgMeta<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub image_url: Option<&'a str>,
    pub canonical_url: &'a str,
    pub redirect_url: Option<&'a str>,
}

/// Renders an OpenGraph HTML document for social link previews (iMessage, WhatsApp, X, Slack).
pub fn render_og_html(meta: &OgMeta<'_>) -> String {
    let title = escape_html(meta.title);
    let desc = escape_html(meta.description);
    let url = escape_html(meta.canonical_url);
    let image_tags = meta
        .image_url
        .filter(|s| !s.is_empty())
        .map(|img| {
            let e = escape_html(img);
            format!(
                "<meta property=\"og:image\" content=\"{e}\">\n<meta name=\"twitter:image\" content=\"{e}\">\n<meta name=\"twitter:card\" content=\"summary_large_image\">"
            )
        })
        .unwrap_or_else(|| "<meta name=\"twitter:card\" content=\"summary\">".to_owned());
    let refresh = meta
        .redirect_url
        .filter(|s| !s.is_empty())
        .map(|r| {
            format!(
                "<meta http-equiv=\"refresh\" content=\"0;url={}\">",
                escape_html(r)
            )
        })
        .unwrap_or_default();

    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>{title}</title>\n<meta property=\"og:type\" content=\"website\">\n<meta property=\"og:title\" content=\"{title}\">\n<meta property=\"og:description\" content=\"{desc}\">\n<meta property=\"og:url\" content=\"{url}\">\n<meta name=\"twitter:title\" content=\"{title}\">\n<meta name=\"twitter:description\" content=\"{desc}\">\n{image_tags}\n{refresh}\n</head>\n<body><p>{title}</p></body>\n</html>"
    )
}

#[derive(Debug, Clone)]
pub struct InterstitialPage<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub app_scheme_url: Option<&'a str>,
    pub ios_store_url: Option<&'a str>,
    pub android_store_url: Option<&'a str>,
    pub web_fallback_url: Option<&'a str>,
    pub click_id: &'a str,
}

/// Renders a lightweight, CSP-friendly smart landing page for desktop visitors or when no
/// automatic store redirect is configured.
pub fn render_interstitial_html(page: &InterstitialPage<'_>) -> String {
    let title = escape_html(page.title);
    let desc = escape_html(page.description);
    let mut actions = String::new();
    if let Some(scheme) = page.app_scheme_url.filter(|s| !s.is_empty()) {
        actions.push_str(&format!(
            "<a class=\"btn primary\" href=\"{}\">Open in App</a>",
            escape_html(scheme)
        ));
    }
    if let Some(ios) = page.ios_store_url.filter(|s| !s.is_empty()) {
        actions.push_str(&format!(
            "<a class=\"btn\" href=\"{}\">Download on App Store</a>",
            escape_html(ios)
        ));
    }
    if let Some(android) = page.android_store_url.filter(|s| !s.is_empty()) {
        actions.push_str(&format!(
            "<a class=\"btn\" href=\"{}\">Get it on Google Play</a>",
            escape_html(android)
        ));
    }
    if let Some(web) = page.web_fallback_url.filter(|s| !s.is_empty()) {
        actions.push_str(&format!(
            "<a class=\"btn\" href=\"{}\">Continue on Web</a>",
            escape_html(web)
        ));
    }
    let click_id = escape_html(page.click_id);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{title}</title>\n<style>body{{margin:0;font-family:system-ui,-apple-system,sans-serif;background:#0a0a0a;color:#fafafa;display:flex;min-height:100vh;align-items:center;justify-content:center;padding:24px}}.card{{max-width:420px;width:100%;background:#141416;border:1px solid #27272a;border-radius:16px;padding:28px;text-align:center}}h1{{margin:0 0 8px;font-size:22px}}p{{margin:0 0 24px;color:#a1a1aa;font-size:15px}}.actions{{display:flex;flex-direction:column;gap:10px}}.btn{{display:block;padding:12px 16px;border-radius:10px;text-decoration:none;font-weight:600;background:#27272a;color:#fafafa}}.btn.primary{{background:#f7b500;color:#0a0a0a}}.meta{{margin-top:20px;font-size:11px;color:#52525b}}</style>\n</head>\n<body><main class=\"card\"><h1>{title}</h1><p>{desc}</p><div class=\"actions\">{actions}</div><div class=\"meta\">Ref: {click_id}</div></main></body>\n</html>"
    )
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_social_bots_and_mobile_uas() {
        assert_eq!(
            classify_user_agent("WhatsApp/2.23.20 A"),
            UserAgentKind::SocialBot
        );
        assert_eq!(
            classify_user_agent("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)"),
            UserAgentKind::Ios
        );
        assert_eq!(
            classify_user_agent("Mozilla/5.0 (Linux; Android 15; Pixel 9)"),
            UserAgentKind::Android
        );
        assert_eq!(
            classify_user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"),
            UserAgentKind::Desktop
        );
    }

    #[test]
    fn play_store_referrer_round_trips_click_id() {
        let out = build_play_store_referrer_url(
            "https://play.google.com/store/apps/details?id=io.fullapp.demo",
            "clk_12345",
            Some("instagram"),
            Some("social"),
            Some("launch"),
        );
        let parsed = Url::parse(&out).unwrap();
        let raw_ref = parsed
            .query_pairs()
            .find(|(k, _)| k == "referrer")
            .map(|(_, v)| v.into_owned())
            .unwrap();
        assert_eq!(
            extract_click_id_from_referrer(&raw_ref).as_deref(),
            Some("clk_12345")
        );
    }
}
