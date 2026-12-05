//! The emails that speak for the developer's app (win-back and payment recovery) and the case
//! tracking the purchase pipeline does for payment recovery.
//!
//! Sources, ported literally: `apps/server/src/mail/templates.ts` (`winbackEmail`,
//! `recoveryEmail`) and `apps/server/src/services/payment-recovery.ts` (`trackRecovery`).

use chrono::{DateTime, Duration, Utc};
use fr_core::events::{DerivedEvent, EventType};

const INK: &str = "#0A0A0A";
const FG3: &str = "#737373";
const BORDER: &str = "#E5E5E5";
const FONT: &str =
    "Manrope, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif";

/// One rendered email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rendered {
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// `esc` in `mail/templates.ts`.
fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// What a win-back (or recovery) email says.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AppMail<'a> {
    pub app_name: &'a str,
    pub subject: &'a str,
    pub heading: &'a str,
    pub body: &'a str,
    pub button_label: &'a str,
    pub offer_url: &'a str,
    pub unsubscribe_url: &'a str,
    pub pixel_url: Option<&'a str>,
    pub reason: Option<&'a str>,
}

/// `winbackEmail`: the app's name on top, the developer's text, one button and an unsubscribe
/// link; an open-tracking image only when the campaign asks for it.
pub(crate) fn winback_email(o: &AppMail<'_>) -> Rendered {
    let paragraphs: Vec<&str> = split_paragraphs(o.body);
    let default_reason = format!(
        "You received this because you subscribed to {}.",
        o.app_name
    );
    let reason = o.reason.unwrap_or(&default_reason);
    let mut html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light\"><title>{}</title></head>",
        esc(o.subject)
    );
    html.push_str("<body style=\"margin:0;padding:0;background:#FFFFFF;\">");
    html.push_str("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"background:#FFFFFF;\"><tr><td align=\"center\" style=\"padding:32px 16px;\">");
    html.push_str(&format!("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:520px;font-family:{FONT};\">"));
    html.push_str(&format!(
        "<tr><td style=\"padding:0 0 20px;font-size:15px;font-weight:600;color:{INK};\">{}</td></tr>",
        esc(o.app_name)
    ));
    html.push_str(&format!(
        "<tr><td style=\"border-top:1px solid {BORDER};padding:28px 0 8px;\">"
    ));
    html.push_str(&format!(
        "<h1 style=\"margin:0 0 16px;font-size:22px;line-height:30px;font-weight:600;letter-spacing:-0.02em;color:{INK};\">{}</h1>",
        esc(o.heading)
    ));
    for paragraph in &paragraphs {
        html.push_str(&format!(
            "<p style=\"margin:0 0 16px;font-size:15px;line-height:24px;color:{INK};\">{}</p>",
            esc(paragraph)
        ));
    }
    html.push_str(&format!(
        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:8px 0 24px;\"><tr><td style=\"background:{INK};\">"
    ));
    html.push_str(&format!(
        "<a href=\"{}\" style=\"display:inline-block;padding:12px 20px;font-size:13px;font-weight:600;letter-spacing:0.05em;text-transform:uppercase;color:#FFFFFF;text-decoration:none;\">{}</a>",
        esc(o.offer_url),
        esc(o.button_label)
    ));
    html.push_str("</td></tr></table></td></tr>");
    html.push_str(&format!(
        "<tr><td style=\"border-top:1px solid {BORDER};padding:20px 0 0;font-size:12px;line-height:18px;color:{FG3};\">"
    ));
    html.push_str(&format!(
        "{} <a href=\"{}\" style=\"color:{FG3};\">Unsubscribe</a>",
        esc(reason),
        esc(o.unsubscribe_url)
    ));
    html.push_str("</td></tr></table></td></tr></table>");
    if let Some(pixel) = o.pixel_url {
        html.push_str(&format!(
            "<img src=\"{}\" width=\"1\" height=\"1\" alt=\"\" style=\"display:block;border:0;width:1px;height:1px;\">",
            esc(pixel)
        ));
    }
    html.push_str("</body></html>");
    let mut lines: Vec<String> = vec![o.heading.to_owned(), String::new()];
    for paragraph in &paragraphs {
        lines.push((*paragraph).to_owned());
        lines.push(String::new());
    }
    lines.push(format!("{}: {}", o.button_label, o.offer_url));
    lines.push(String::new());
    lines.push("--".to_owned());
    lines.push(format!("{reason} Unsubscribe: {}", o.unsubscribe_url));
    Rendered {
        subject: o.subject.to_owned(),
        text: lines.join("\n"),
        html,
    }
}

/// `body.split(/\n{2,}/).map(trim).filter(Boolean)`.
fn split_paragraphs(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("\n\n") {
        out.push(&rest[..at]);
        rest = rest[at..].trim_start_matches('\n');
    }
    out.push(rest);
    out.into_iter()
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .collect()
}

/// `recoveryEmail`: the win-back layout with the "Update payment" link.
pub(crate) fn recovery_email(o: &AppMail<'_>) -> Rendered {
    let reason = format!(
        "You received this because a payment for your {} subscription failed.",
        o.app_name
    );
    winback_email(&AppMail {
        pixel_url: None,
        reason: Some(&reason),
        ..*o
    })
}

/// What changed on one subscription chain, for payment recovery (`trackRecovery`'s argument).
#[derive(Debug, Clone)]
pub(crate) struct ChainChange<'a> {
    pub project_id: &'a str,
    pub customer_id: &'a str,
    pub subscription_id: &'a str,
    pub app_id: Option<&'a str>,
    pub store: &'a str,
    pub store_key: &'a str,
    pub product_id: &'a str,
    pub is_sandbox: bool,
    pub derived: &'a [DerivedEvent],
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub grace_period_expires_at: Option<DateTime<Utc>>,
    pub price_usd: Option<f64>,
    pub transaction_id: &'a str,
    pub now: DateTime<Utc>,
}

/// `trackRecovery`: opens a case on BILLING_ISSUE, closes the open one as recovered on RENEWAL (or
/// lost once the window passed), or as lost on a refund. Never fails the purchase path: an error
/// is logged.
pub(crate) async fn track_recovery(client: &fr_db::Client, change: &ChainChange<'_>) {
    if let Err(error) = track(client, change).await {
        eprintln!(
            "payment recovery: tracking {} {} failed: {error}",
            change.store, change.store_key
        );
    }
}

async fn track(
    client: &fr_db::Client,
    o: &ChainChange<'_>,
) -> Result<(), fr_db::models::QueryError> {
    use fr_db::lifecycle as db;
    let has = |kind: EventType| o.derived.iter().any(|d| d.event_type == kind);
    let renewal = has(EventType::Renewal);
    let refund = o
        .derived
        .iter()
        .any(|d| d.event_type == EventType::Cancellation && d.is_refund == Some(true));
    let open = db::open_recovery_case(client, o.project_id, o.store, o.store_key).await?;
    let settings = || async {
        let (raw, _) = db::recovery_project(client, o.project_id).await?;
        Ok::<_, fr_db::models::QueryError>(db::recovery_settings_of(raw.as_ref()))
    };
    if let Some(case) = &open {
        if renewal {
            let window = Duration::days(settings().await?.window_days);
            if o.now <= case.detected_at + window {
                let attributed = case.first_sent_at.is_some_and(|sent| sent <= o.now);
                db::recover_case(
                    client,
                    &case.id,
                    o.transaction_id,
                    o.price_usd.unwrap_or(0.0),
                    attributed,
                    o.now,
                )
                .await?;
            } else {
                db::lose_case(client, &case.id, "window_passed", o.now).await?;
            }
        } else if refund {
            db::lose_case(client, &case.id, "refunded", o.now).await?;
        } else if o.customer_id != case.customer_id {
            // The chain moved to another customer (a transfer or merge): the case follows it.
            db::move_case(client, &case.id, o.customer_id, o.now).await?;
        }
    }
    // A chain first seen already in a billing issue (an import, a first webhook) derives
    // INITIAL_PURCHASE, not BILLING_ISSUE.
    let issue_now = has(EventType::BillingIssue)
        || (has(EventType::InitialPurchase) && o.billing_issues_detected_at.is_some() && !refund);
    if issue_now && (open.is_none() || renewal || refund) {
        let settings = settings().await?;
        let detected = o
            .billing_issues_detected_at
            .filter(|at| *at <= o.now)
            .unwrap_or(o.now);
        // A billing issue already older than the window (imported history) can never be
        // recovered: no case, so it never shows up as a fresh loss.
        if detected + Duration::days(settings.window_days) < o.now {
            return Ok(());
        }
        let next_step_at = settings
            .steps
            .first()
            .and_then(|step| step.get("day"))
            .and_then(serde_json::Value::as_i64)
            .map(|day| detected + Duration::days(day));
        db::open_case(
            client,
            &db::NewCase {
                id: &fr_db::purchases::new_id(client, "rcv_", 16).await?,
                project_id: o.project_id,
                customer_id: o.customer_id,
                subscription_id: o.subscription_id,
                app_id: o.app_id,
                store: o.store,
                store_key: o.store_key,
                product_id: o.product_id,
                is_sandbox: o.is_sandbox,
                detected_at: detected,
                grace_expires_at: o.grace_period_expires_at,
                at_risk_usd: o.price_usd,
                next_step_at,
                // Link tokens: 32 random hex characters from the database (as `center_token`'s
                // default), so this path needs no other randomness source.
                token: &fr_db::purchases::new_id(client, "", 32).await?,
                center_token: &fr_db::purchases::new_id(client, "", 32).await?,
                now: o.now,
            },
        )
        .await?;
    } else if let Some(case) = &open
        && !renewal
        && !refund
        && let Some(grace) = o.grace_period_expires_at
        && case.grace_expires_at != Some(grace)
    {
        db::set_case_grace(client, &case.id, grace, o.now).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_email_splits_paragraphs_and_escapes() {
        let mail = winback_email(&AppMail {
            app_name: "Scan & Go",
            subject: "Come back",
            heading: "We miss you",
            body: "First line.\n\n\nSecond <b>one</b>.\n\n  ",
            button_label: "Resubscribe",
            offer_url: "https://up.example/v1/winback/c/tok",
            unsubscribe_url: "https://up.example/v1/winback/u/tok",
            pixel_url: Some("https://up.example/v1/winback/o/tok"),
            reason: None,
        });
        assert!(mail.html.contains(">Scan &amp; Go</td>"));
        assert!(mail.html.contains("<p style=\"margin:0 0 16px;font-size:15px;line-height:24px;color:#0A0A0A;\">Second &lt;b&gt;one&lt;/b&gt;.</p>"));
        assert!(mail.html.contains("/v1/winback/o/tok"));
        assert_eq!(
            mail.text,
            "We miss you\n\nFirst line.\n\nSecond <b>one</b>.\n\nResubscribe: https://up.example/v1/winback/c/tok\n\n--\nYou received this because you subscribed to Scan & Go. Unsubscribe: https://up.example/v1/winback/u/tok"
        );
        let recovery = recovery_email(&AppMail {
            pixel_url: Some("https://never"),
            ..AppMail {
                app_name: "Scan",
                subject: "s",
                heading: "h",
                body: "b",
                button_label: "Update payment",
                offer_url: "https://l",
                unsubscribe_url: "https://u",
                pixel_url: None,
                reason: None,
            }
        });
        assert!(!recovery.html.contains("https://never"));
        assert!(
            recovery
                .text
                .ends_with("a payment for your Scan subscription failed. Unsubscribe: https://u")
        );
    }
}
