//! The onboarding emails' copy and layout (`apps/server/src/mail/journeys.ts`).
//!
//! Each email is built from blocks (a lead, paragraphs, a big number, a receipt card, lists, a
//! checklist, a prompt to copy, a button) in DESIGN.md's tokens: white, near-black ink, grey
//! hairlines, square corners, the gold accent. Copy uses a tiny inline markup: `**bold**`,
//! `` `code` `` and `[label](url)`. Links to the instance's own host get UTM tags.
//!
//! Differences from the TypeScript, on purpose:
//! - the brand is FullRevenue; documentation links point to the Markdown pages in the repository
//!   (`apps/site-rust/static/docs/<path>.md` on GitHub) because no docs site is deployed;
//! - the picture blocks (tutorial video covers and dashboard screenshots hosted on the former
//!   marketing site) are left out, since no instance hosts those images, and the header logo is
//!   the word "FullRevenue" instead of an image;
//! - the mail comes from a `no-reply` address, so the "just reply" line points to GitHub issues.

use std::sync::LazyLock;

use regex::Regex;

use crate::web_pages::esc;

const INK: &str = "#0A0A0A";
const FG2: &str = "#4A4A4A";
const FG3: &str = "#737373";
const BORDER: &str = "#E5E5E5";
const PANEL: &str = "#F7F7F7";
const GOLD: &str = "#F7B500";
const UP: &str = "#587A27";
const FONT: &str =
    "Manrope, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif";
const MONO: &str = "'Geist Mono', ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";
/// The repository: docs pages, the AI tools' setup file and the footer link.
const REPO: &str = "https://github.com/fullappio/fullrevenue";
const LLMS_TXT: &str =
    "https://raw.githubusercontent.com/fullappio/fullrevenue/main/apps/site-rust/static/llms.txt";

/// `StepId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum StepId {
    #[default]
    Welcome,
    VerifyReminder,
    ConnectApp,
    StoreKeys,
    Paywall,
    NeedHand,
    SideBySide,
    Cutover,
    FirstSale,
    StandardWelcome,
    TeammateWelcome,
}

impl StepId {
    /// `STEP_IDS`, in the TypeScript's order.
    pub const ALL: [StepId; 11] = [
        StepId::Welcome,
        StepId::VerifyReminder,
        StepId::ConnectApp,
        StepId::StoreKeys,
        StepId::Paywall,
        StepId::NeedHand,
        StepId::SideBySide,
        StepId::Cutover,
        StepId::FirstSale,
        StepId::StandardWelcome,
        StepId::TeammateWelcome,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StepId::Welcome => "welcome",
            StepId::VerifyReminder => "verify_reminder",
            StepId::ConnectApp => "connect_app",
            StepId::StoreKeys => "store_keys",
            StepId::Paywall => "paywall",
            StepId::NeedHand => "need_hand",
            StepId::SideBySide => "side_by_side",
            StepId::Cutover => "cutover",
            StepId::FirstSale => "first_sale",
            StepId::StandardWelcome => "standard_welcome",
            StepId::TeammateWelcome => "teammate_welcome",
        }
    }

    pub fn parse(value: &str) -> Option<StepId> {
        StepId::ALL.into_iter().find(|step| step.as_str() == value)
    }

    /// `ONBOARDING`: steps whose footer says they stop once the app is live.
    fn onboarding(self) -> bool {
        matches!(
            self,
            StepId::Welcome
                | StepId::VerifyReminder
                | StepId::ConnectApp
                | StepId::StoreKeys
                | StepId::Paywall
                | StepId::NeedHand
                | StepId::SideBySide
        )
    }
}

/// Where the account is in setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub test_purchase: bool,
    pub app: bool,
    pub store: bool,
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SdkCtx {
    pub platform: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaleCtx {
    pub product: String,
    pub amount: Option<String>,
    pub country: Option<String>,
    pub existing: bool,
}

/// `JourneyCtx`: what a step's copy may use. Everything optional is filled only for the steps
/// that need it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JourneyCtx {
    pub step: StepId,
    /// The instance's origin, e.g. `https://up.mabza.dev`.
    pub app: String,
    pub first: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub unsubscribe_url: String,
    /// The welcome's path links: `{path_base}?path=new|revenuecat` records the reader's path.
    pub path_base: Option<String>,
    pub verify_url: Option<String>,
    pub progress: Option<Progress>,
    pub test_purchase: bool,
    pub sdk: Option<SdkCtx>,
    pub sale: Option<SaleCtx>,
    /// The project has an app (any store), so this is more than an empty sign-up.
    pub app_created: bool,
    pub imported_customers: i64,
    /// Moving from RevenueCat (chose that path, or imported).
    pub migrating: bool,
    /// The first live sale's date, "September 12".
    pub live_since: Option<String>,
    /// The first RevenueCat import's date, "October 2".
    pub imported_on: Option<String>,
    /// A month's bill on each: `(FullRevenue, RevenueCat)`.
    pub bills: Option<(f64, f64)>,
    pub inviter: Option<String>,
    /// The recipient, for the footer's "This landed in …" line.
    pub to: Option<String>,
}

/// A rendered email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// The building blocks an email is made of (the ones the copy uses).
enum Block {
    Lead(String),
    P(String),
    Stat {
        value: String,
        label: String,
        up: bool,
    },
    Receipt {
        title: String,
        rows: Vec<(String, String)>,
    },
    Checklist(Vec<(String, String)>),
    Ol(Vec<String>),
    List(Vec<String>),
    Prompts(Vec<String>),
    Button {
        label: String,
        url: String,
        secondary: Option<(String, String)>,
    },
}

struct JourneyMail {
    subject: String,
    preheader: String,
    heading: Option<String>,
    blocks: Vec<Block>,
}

// ---- helpers ---------------------------------------------------------------------------------

/// `usd`: whole dollars with thousands separators.
fn usd(n: f64) -> String {
    let negative = n < 0.0;
    let whole = fr_core::js::js_round(n.abs()) as i64;
    let digits = whole.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${out}", if negative { "-" } else { "" })
}

/// `toLocaleString("en-US")` of a count.
fn count(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    Some(host.split(':').next()?.to_lowercase())
}

/// `tag`: adds UTM tags to links on the instance's own host; other links stay as they are.
fn tag(url: &str, step: StepId, app: &str) -> String {
    let Some(host) = host_of(url) else {
        return url.to_owned();
    };
    let own = host_of(app);
    if Some(&host) != own.as_ref() && host != "localhost" {
        return url.to_owned();
    }
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (url, None),
    };
    let path_start = before_fragment
        .split_once("://")
        .map(|(scheme, rest)| scheme.len() + 3 + rest.find('/').unwrap_or(rest.len()))
        .unwrap_or(0);
    if before_fragment[path_start..].starts_with("/auth/") {
        return url.to_owned();
    }
    let (base, query) = match before_fragment.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (before_fragment, None),
    };
    let mut pairs: Vec<String> = query
        .map(|query| {
            query
                .split('&')
                .filter(|pair| !pair.is_empty() && !pair.starts_with("utm_"))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    pairs.push("utm_source=fullrevenue".to_owned());
    pairs.push("utm_medium=email".to_owned());
    pairs.push("utm_campaign=journeys".to_owned());
    pairs.push(format!("utm_content={}", step.as_str()));
    // `new URL(…).toString()` gives a bare origin its `/`.
    let base = if path_start >= base.len() {
        format!("{base}/")
    } else {
        base.to_owned()
    };
    let mut out = format!("{base}?{}", pairs.join("&"));
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*(.+?)\*\*").expect("regex"));
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`]+)`").expect("regex"));
static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\(([^)]+)\)").expect("regex"));
static URLS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:https?://|www\.)\S+").expect("regex"));
static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\[\]()*`\\]").expect("regex"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("regex"));

/// `inline`: the markup to plain text.
fn inline_text(s: &str, step: StepId, app: &str) -> String {
    let s = BOLD.replace_all(s, "$1");
    let s = CODE.replace_all(&s, "$1");
    LINK.replace_all(&s, |caps: &regex::Captures| {
        format!("{} ({})", &caps[1], tag(&caps[2], step, app))
    })
    .into_owned()
}

/// `inline`: the markup to HTML, escaped first.
fn inline_html(s: &str, step: StepId, app: &str) -> String {
    let escaped = esc(s);
    let s = BOLD.replace_all(
        &escaped,
        format!("<strong style=\"font-weight:700;color:{INK};\">$1</strong>").as_str(),
    );
    let s = CODE.replace_all(
        &s,
        format!(
            "<code style=\"font-family:{MONO};font-size:13px;background:{PANEL};border:1px solid {BORDER};padding:1px 5px;\">$1</code>"
        )
        .as_str(),
    );
    LINK.replace_all(&s, |caps: &regex::Captures| {
        let url = tag(&caps[2].replace("&amp;", "&"), step, app).replace('&', "&amp;");
        format!(
            "<a href=\"{url}\" style=\"color:{INK};text-decoration:underline;text-underline-offset:2px;\">{}</a>",
            &caps[1]
        )
    })
    .into_owned()
}

fn proj(c: &JourneyCtx) -> String {
    c.project_name
        .clone()
        .unwrap_or_else(|| "your project".to_owned())
}

fn dash(c: &JourneyCtx, path: &str) -> String {
    match &c.project_id {
        Some(id) => format!("{}/projects/{id}{path}", c.app),
        None => format!("{}/", c.app),
    }
}

/// A documentation page in the repository (`docs(path)`); an anchor may follow.
fn docs(path: &str) -> String {
    format!("{REPO}/blob/main/apps/site-rust/static/docs/{path}.md")
}

fn button(label: &str, url: String) -> Block {
    Block::Button {
        label: label.to_owned(),
        url,
        secondary: None,
    }
}

// ---- the emails ------------------------------------------------------------------------------

fn welcome(c: &JourneyCtx) -> JourneyMail {
    let switch = c
        .path_base
        .as_ref()
        .map(|base| format!("{base}?path=revenuecat"))
        .unwrap_or_else(|| docs("migrate"));
    JourneyMail {
        subject: "Welcome to FullRevenue".to_owned(),
        preheader: "Make your first test purchase in about five minutes. No App Store account needed.".to_owned(),
        heading: Some(match &c.first {
            Some(first) => format!("Welcome to FullRevenue, {first}"),
            None => "Welcome to FullRevenue".to_owned(),
        }),
        blocks: vec![
            Block::Lead("FullRevenue runs your app's in-app purchases and subscriptions on the App Store, Google Play and the web. It checks every purchase with the store, unlocks paid features in your app and shows you the revenue.".to_owned()),
            Block::P("Start with a test purchase from the dashboard. It needs no App Store or Google Play account, and you pay nothing until your apps make $10,000 a month.".to_owned()),
            Block::Button {
                label: "Make your first test purchase".to_owned(),
                url: dash(c, "/overview"),
                secondary: Some(("Switching from RevenueCat? Start here".to_owned(), switch)),
            },
        ],
    }
}

fn verify_reminder(c: &JourneyCtx) -> JourneyMail {
    JourneyMail {
        subject: "Confirm your email to create secret API keys".to_owned(),
        preheader: "A fresh link that works for 24 hours.".to_owned(),
        heading: Some("Confirm your email".to_owned()),
        blocks: vec![
            Block::Lead("Please confirm your email address. FullRevenue needs it before you can create secret API keys or invite teammates. The link works for 24 hours.".to_owned()),
            button(
                "Confirm my email",
                c.verify_url.clone().unwrap_or_else(|| format!("{}/", c.app)),
            ),
        ],
    }
}

fn connect_app(c: &JourneyCtx) -> JourneyMail {
    let mut items = Vec::new();
    if c.progress.is_some_and(|progress| progress.store) {
        items.push("**Already selling?** Turn on **Track new purchases from server-to-server notifications** on each app's page, so each current subscriber appears at their next renewal or change.".to_owned());
    }
    items.push(format!("**Your platform:** iOS, Android, Flutter, React Native, Expo, Capacitor, Unity and the web each have a [setup page]({}).", docs("sdks")));
    items.push(format!(
        "**Your API key:** copy it from [API keys]({}) in the dashboard.",
        dash(c, "/api-keys")
    ));
    items.push(format!(
        "**Using an AI coding tool?** Point it at [llms.txt]({LLMS_TXT}) and ask it to add FullRevenue."
    ));
    JourneyMail {
        subject: if c.test_purchase {
            "Your test purchase worked. Next, add FullRevenue to your app".to_owned()
        } else {
            "Add FullRevenue to your app".to_owned()
        },
        preheader: "Set up the SDK for your platform and add your API key.".to_owned(),
        heading: Some(if c.test_purchase {
            "Your test purchase worked".to_owned()
        } else {
            "Add FullRevenue to your app".to_owned()
        }),
        blocks: vec![
            Block::Lead("Next, set up the SDK in your app and add your API key, so it can load your products, show a paywall and unlock paid features.".to_owned()),
            Block::List(items),
            button(
                "Add FullRevenue to my app",
                docs("getting-started/connect-your-app"),
            ),
        ],
    }
}

fn store_keys(c: &JourneyCtx) -> JourneyMail {
    let app = match &c.sdk {
        Some(sdk) => format!("Your {} app", sdk.platform),
        None => "Your app".to_owned(),
    };
    JourneyMail {
        subject: "Your app is connected. Next, connect your store".to_owned(),
        preheader: "Store credentials let FullRevenue check every purchase and hear about renewals and refunds.".to_owned(),
        heading: Some("Your app is connected".to_owned()),
        blocks: vec![
            Block::Lead(format!("{app} is talking to FullRevenue. Next, connect your store, so FullRevenue can check every purchase and hear about renewals and refunds even when nobody opens the app.")),
            Block::List(vec![
                format!("**App Store:** add an In-App Purchase key, then paste FullRevenue's notification URL into App Store Connect. The [App Store guide]({}) shows both.", docs("guides/app-store")),
                format!("**Google Play:** add a service account and turn on real-time notifications. The [Google Play guide]({}) covers both.", docs("guides/google-play")),
                format!("**Products already in the store?** [Import them]({}) instead of typing them again.", docs("guides/import-products")),
            ]),
            button("Connect my store", dash(c, "/apps")),
        ],
    }
}

fn paywall(c: &JourneyCtx) -> JourneyMail {
    JourneyMail {
        subject: "Add a paywall that sells".to_owned(),
        preheader: "Start from a template and change it from the dashboard, without a new release.".to_owned(),
        heading: Some("Add a paywall that sells".to_owned()),
        blocks: vec![
            Block::Lead("Your store is connected. The paywall is the screen where people choose a plan and pay, so it decides how much your app earns.".to_owned()),
            Block::List(vec![
                "**Start from a template** and change the words, plans and colors in the dashboard.".to_owned(),
                "**Add the paywall view from the SDK to your app once.** After that, your changes reach the app without a new release.".to_owned(),
                format!("**Want the details?** The [paywall guide]({}) walks through it.", docs("guides/paywalls")),
            ]),
            button("Pick a paywall template", dash(c, "/paywalls/templates")),
        ],
    }
}

fn need_hand(c: &JourneyCtx) -> JourneyMail {
    let p = c.progress.unwrap_or(Progress {
        test_purchase: c.test_purchase,
        ..Progress::default()
    });
    let stuck =
        |subject: &str, preheader: &str, mut blocks: Vec<Block>, label: &str, url: String| {
            blocks.push(button(label, url));
            JourneyMail {
                subject: subject.to_owned(),
                preheader: preheader.to_owned(),
                heading: Some(subject.to_owned()),
                blocks,
            }
        };
    if c.migrating && c.imported_on.is_none() {
        return stuck(
            "Bring your RevenueCat project over",
            "One command copies your catalog, customers and purchase history.",
            vec![Block::Lead(format!(
                "One command copies your apps, products, offerings, customers and purchase history into {}. Running it twice changes nothing, and RevenueCat keeps working while you check the result.",
                proj(c)
            ))],
            "Open the import guide",
            docs("migrate/importer"),
        );
    }
    if c.migrating {
        return stuck(
            "FullRevenue isn't hearing from your stores yet",
            "Set up forwarding so RevenueCat and FullRevenue both see every renewal.",
            vec![Block::Lead(format!(
                "Your RevenueCat data is in {}, but no store notifications have reached FullRevenue since the import. Set RevenueCat's notification URL as the forwarding address on each app's page, then point the stores at FullRevenue, so neither side misses a renewal.",
                proj(c)
            ))],
            "Open the side-by-side guide",
            docs("migrate/dual-run"),
        );
    }
    if p.app {
        return stuck(
            "Connect your store to start selling",
            "Each app's page lists exactly what is missing.",
            vec![Block::Lead("Your app talks to FullRevenue, but no store is connected yet, so FullRevenue can't check real purchases. Each app's page in the dashboard lists exactly what is missing, and the store guides walk through every field.".to_owned())],
            "Connect my store",
            dash(c, "/apps"),
        );
    }
    if p.test_purchase || p.store || c.app_created {
        let ask = if p.store {
            "Move my app's in-app purchases to FullRevenue"
        } else {
            "Add in-app purchases to my app with FullRevenue"
        };
        return stuck(
            "Let your AI coding tool add FullRevenue",
            "Paste one prompt into Claude Code, Cursor or Codex.",
            vec![
                Block::Lead("Your app hasn't connected to FullRevenue yet. If you use an AI coding tool, paste this prompt and it reads our setup guide and adds FullRevenue to your app:".to_owned()),
                Block::Prompts(vec![format!("{ask}. Read {LLMS_TXT}, follow the setup for my platform, and use the public API key I copy from the FullRevenue dashboard.")]),
            ],
            "Open the setup guide",
            docs("getting-started/connect-your-app"),
        );
    }
    stuck(
        "Your first test purchase takes five minutes",
        "No App Store or Google Play account needed.",
        vec![Block::Lead(format!(
            "{} is ready. A test purchase from the dashboard shows how FullRevenue works from start to finish, and it needs no App Store or Google Play account.",
            proj(c)
        ))],
        "Make a test purchase",
        dash(c, "/overview"),
    )
}

fn side_by_side(c: &JourneyCtx) -> JourneyMail {
    let mut blocks = Vec::new();
    if c.imported_customers > 0 {
        blocks.push(Block::Stat {
            value: count(c.imported_customers),
            label: format!(
                "customers imported into {}, with their purchase history",
                proj(c)
            ),
            up: false,
        });
    }
    blocks.push(Block::Lead("Next, run RevenueCat and FullRevenue side by side so both see every renewal. Your app keeps talking to RevenueCat until you ship the update. Do these in order:".to_owned()));
    blocks.push(Block::Ol(vec![
        "Add each app's store credentials in FullRevenue.".to_owned(),
        "Forward store notifications to RevenueCat.".to_owned(),
        "Point the stores at FullRevenue.".to_owned(),
        "Compare both sides for a week. The guide shows how.".to_owned(),
    ]));
    blocks.push(button(
        "Open the side-by-side guide",
        docs("migrate/dual-run"),
    ));
    JourneyMail {
        subject: "Your RevenueCat data is in. Next, run both side by side".to_owned(),
        preheader:
            "Forward store notifications to RevenueCat first, so neither side misses a renewal."
                .to_owned(),
        heading: Some("Your RevenueCat data is in".to_owned()),
        blocks,
    }
}

fn cutover(c: &JourneyCtx) -> JourneyMail {
    let (fr, rc) = c.bills.unwrap_or((0.0, 0.0));
    let fr_month = fr_core::js::js_round(fr);
    let rc_month = fr_core::js::js_round(rc);
    let save = (rc_month - fr_month) * 12.0;
    let saving = c.bills.is_some() && save > 0.0;
    let mut blocks = Vec::new();
    if saving {
        blocks.push(Block::Stat {
            value: usd(save),
            label: format!("saved a year: {} a month on FullRevenue against {} at RevenueCat's list price, at your last 7 days' pace", usd(fr_month), usd(rc_month)),
            up: true,
        });
    }
    let since = c
        .live_since
        .as_ref()
        .map(|since| format!(" since {since}"))
        .unwrap_or_default();
    blocks.push(Block::P(format!("{} has recorded live sales on FullRevenue{since}, and your app update is reaching your customers. Turn RevenueCat off when all three are true:", proj(c))));
    blocks.push(Block::Checklist(vec![
        (
            "The numbers match".to_owned(),
            "The comparison in the cutover checklist shows no differences.".to_owned(),
        ),
        (
            "Most users have updated".to_owned(),
            "Older app versions still talk to RevenueCat.".to_owned(),
        ),
        (
            "Webhooks move together".to_owned(),
            "Point your backend's webhooks at FullRevenue in the hour you turn RevenueCat's off."
                .to_owned(),
        ),
    ]));
    blocks.push(button(
        "Open the cutover checklist",
        docs("migrate/cutover-checklist"),
    ));
    JourneyMail {
        subject: if saving {
            format!(
                "Ready to turn RevenueCat off? You could save {} a year",
                usd(save)
            )
        } else {
            "Ready to turn RevenueCat off?".to_owned()
        },
        preheader: if c.bills.is_some() {
            format!(
                "At your last 7 days' pace: {} a month on FullRevenue, {} at RevenueCat's list price.",
                usd(fr_month),
                usd(rc_month)
            )
        } else {
            "Your cutover checklist.".to_owned()
        },
        heading: Some(match &c.live_since {
            Some(since) => format!("Live sales on FullRevenue since {since}"),
            None => "Live sales on FullRevenue".to_owned(),
        }),
        blocks,
    }
}

fn first_sale(c: &JourneyCtx) -> JourneyMail {
    let mut rows: Vec<Block> = Vec::new();
    if let Some(sale) = &c.sale {
        let mut lines = vec![("Product".to_owned(), sale.product.clone())];
        if let Some(amount) = &sale.amount {
            lines.push(("Amount".to_owned(), amount.clone()));
        }
        if let Some(country) = &sale.country {
            lines.push(("Customer in".to_owned(), country.clone()));
        }
        rows.push(Block::Receipt {
            title: format!("{}: first sale on FullRevenue", proj(c)),
            rows: lines,
        });
    }
    let preheader = match &c.sale {
        Some(sale) => format!(
            "{}{}.",
            sale.product,
            sale.amount
                .as_ref()
                .map(|amount| format!(" for {amount}"))
                .unwrap_or_default()
        ),
        None => "Store notifications are reaching FullRevenue.".to_owned(),
    };
    let app = c.progress.is_some_and(|progress| progress.app);
    if c.migrating {
        let lead = if app {
            "FullRevenue now records sales alongside RevenueCat, and a build of your app talks to FullRevenue. Let both run for a few days, then compare them."
        } else {
            "Store notifications reach FullRevenue, so it records sales alongside RevenueCat. Next, ship the app update that points your app at FullRevenue. Older versions keep using RevenueCat until you turn it off."
        };
        rows.push(Block::Lead(lead.to_owned()));
        rows.push(if app {
            button(
                "How to compare",
                format!(
                    "{}#check-the-result-with-import-verify",
                    docs("migrate/importer")
                ),
            )
        } else {
            button("Plan the app update", docs("migrate/sdk-changes"))
        });
        return JourneyMail {
            subject: format!("FullRevenue recorded its first {} sale", proj(c)),
            preheader,
            heading: Some("Sales are reaching FullRevenue".to_owned()),
            blocks: rows,
        };
    }
    if c.sale.as_ref().is_some_and(|sale| sale.existing) {
        rows.push(Block::Lead(format!("Your store is sending purchases and renewals to FullRevenue, so revenue and subscribers for {} update as sales come in.", proj(c))));
        rows.push(Block::Button {
            label: "See it on your dashboard".to_owned(),
            url: dash(c, "/overview"),
            secondary: (!app).then(|| {
                (
                    "Next: add FullRevenue to your app".to_owned(),
                    docs("getting-started/connect-your-app"),
                )
            }),
        });
        return JourneyMail {
            subject: format!("FullRevenue recorded its first {} sale", proj(c)),
            preheader,
            heading: Some("Sales are reaching FullRevenue".to_owned()),
            blocks: rows,
        };
    }
    rows.push(Block::Lead(format!(
        "Congratulations. A real customer paid for what you built, and {} is live.",
        proj(c)
    )));
    rows.push(button("See it on your dashboard", dash(c, "/overview")));
    JourneyMail {
        subject: "You made your first real sale".to_owned(),
        preheader,
        heading: Some("Your first real sale".to_owned()),
        blocks: rows,
    }
}

fn standard_welcome(c: &JourneyCtx) -> JourneyMail {
    let row = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    JourneyMail {
        subject: "You're on FullRevenue Pro".to_owned(),
        preheader: "$0 until your apps make $10,000 a month, then 0.5% above it, never more than $999.".to_owned(),
        heading: Some("You're on Pro".to_owned()),
        blocks: vec![
            Block::Receipt {
                title: "Your plan".to_owned(),
                rows: vec![
                    row("Plan", "Pro"),
                    row("Up to $10,000 a month", "$0"),
                    row("Above $10,000 a month", "0.5%"),
                    row("Never more than", "$999 a month"),
                    row("First invoice", "1st of next month"),
                ],
            },
            Block::Lead("Thank you for starting Pro. Live charts, customer data and webhooks keep running, the rate never rises, and there's no proration. Pro also adds single sign-on, organizations and custom roles for your team.".to_owned()),
            button("See billing and invoices", format!("{}/account/billing", c.app)),
        ],
    }
}

fn teammate_welcome(c: &JourneyCtx) -> JourneyMail {
    let who = match &c.inviter {
        Some(inviter) => format!("{inviter} added you"),
        None => "You were added".to_owned(),
    };
    JourneyMail {
        subject: format!("You're in {} on FullRevenue", proj(c)),
        preheader: "Revenue, subscribers and every purchase, in one place.".to_owned(),
        heading: Some(format!("Welcome to {}", proj(c))),
        blocks: vec![
            Block::Lead(format!(
                "{who} to {} on FullRevenue, where the app's purchases, subscribers and revenue live.",
                proj(c)
            )),
            Block::List(vec![
                "**Overview:** revenue, subscribers and trials, compared with the period before."
                    .to_owned(),
                "**Customers:** look anyone up by user ID, email or transaction ID.".to_owned(),
                "**Charts:** more than 40, from revenue to trial conversion.".to_owned(),
            ]),
            button("Open the Overview", dash(c, "/overview")),
        ],
    }
}

fn email_of(c: &JourneyCtx) -> JourneyMail {
    match c.step {
        StepId::Welcome => welcome(c),
        StepId::VerifyReminder => verify_reminder(c),
        StepId::ConnectApp => connect_app(c),
        StepId::StoreKeys => store_keys(c),
        StepId::Paywall => paywall(c),
        StepId::NeedHand => need_hand(c),
        StepId::SideBySide => side_by_side(c),
        StepId::Cutover => cutover(c),
        StepId::FirstSale => first_sale(c),
        StepId::StandardWelcome => standard_welcome(c),
        StepId::TeammateWelcome => teammate_welcome(c),
    }
}

// ---- layout ----------------------------------------------------------------------------------

fn row(inner: &str, bottom: u32) -> String {
    format!("<tr><td style=\"padding:0 0 {bottom}px;\">{inner}</td></tr>")
}

fn label(text: &str) -> String {
    format!(
        "<p style=\"margin:0 0 8px;font-size:11px;line-height:16px;font-weight:700;letter-spacing:0.08em;text-transform:uppercase;color:{FG3};\">{}</p>",
        esc(text)
    )
}

fn boxed(inner: &str, style: &str) -> String {
    format!(
        "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td style=\"{style}\">{inner}</td></tr></table>"
    )
}

fn render(c: &JourneyCtx, m: JourneyMail) -> Rendered {
    let s = c.step;
    let app = c.app.as_str();
    let t = |x: &str| inline_text(x, s, app);
    let h = |x: &str| inline_html(x, s, app);
    let where_ = match &c.to {
        Some(to) => format!("This landed in {to} because you"),
        None => "You're getting this because you".to_owned(),
    };
    let reason = if s.onboarding() {
        format!(
            "{where_} signed up for FullRevenue Cloud. Setup emails stop once your app is live."
        )
    } else {
        format!("{where_} have a FullRevenue Cloud account.")
    };
    let prefs = tag(&format!("{app}/account/notifications"), s, app);
    let pad = "&#8203;&nbsp;".repeat(110usize.saturating_sub(m.preheader.chars().count()));

    let block = |b: &Block| -> String {
        match b {
            Block::Lead(text) => row(&format!("<p style=\"margin:0;font-size:17px;line-height:27px;color:{INK};\">{}</p>", h(text)), 22),
            Block::P(text) => row(&format!("<p style=\"margin:0;font-size:16px;line-height:26px;color:{FG2};\">{}</p>", h(text)), 22),
            Block::Stat { value, label: text, up } => row(&format!(
                "<p style=\"margin:0;font-size:44px;line-height:50px;font-weight:700;letter-spacing:-0.04em;color:{};\">{}</p><p style=\"margin:4px 0 0;font-size:14px;line-height:20px;color:{FG3};\">{}</p>",
                if *up { UP } else { INK },
                esc(value),
                h(text)
            ), 22),
            Block::Receipt { title, rows } => {
                let lines: String = rows
                    .iter()
                    .enumerate()
                    .map(|(i, (k, v))| {
                        let top = if i > 0 { format!("border-top:1px dashed {BORDER};") } else { String::new() };
                        format!("<tr><td style=\"padding:9px 0;{top}font-size:14px;line-height:20px;color:{FG3};\">{}</td><td style=\"padding:9px 0;{top}font-size:15px;line-height:20px;color:{INK};font-weight:700;text-align:right;\">{}</td></tr>", esc(k), esc(v))
                    })
                    .collect();
                row(&boxed(
                    &format!("{}<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"border-collapse:collapse;\">{lines}</table>", label(title)),
                    &format!("border:1px solid {INK};border-top:4px solid {GOLD};padding:16px 18px 8px;"),
                ), 22)
            }
            Block::Checklist(items) => row(&items.iter().map(|(title, text)| format!(
                "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 12px;\"><tr><td valign=\"top\" style=\"width:30px;padding:3px 0 0;\"><div style=\"width:14px;height:14px;border:2px solid {INK};\"></div></td><td valign=\"top\"><p style=\"margin:0;font-size:15px;line-height:22px;font-weight:700;color:{INK};\">{}</p><p style=\"margin:2px 0 0;font-size:14px;line-height:22px;color:{FG2};\">{}</p></td></tr></table>",
                h(title), h(text)
            )).collect::<String>(), 12),
            Block::Ol(items) => row(&format!("<ol style=\"margin:0;padding:0 0 0 22px;\">{}</ol>", items.iter().map(|x| format!("<li style=\"margin:0 0 8px;padding-left:4px;font-size:15px;line-height:23px;color:{FG2};\">{}</li>", h(x))).collect::<String>()), 16),
            Block::List(items) => row(&format!("<ul style=\"margin:0;padding:0 0 0 20px;\">{}</ul>", items.iter().map(|x| format!("<li style=\"margin:0 0 8px;padding-left:2px;font-size:15px;line-height:23px;color:{FG2};\">{}</li>", h(x))).collect::<String>()), 16),
            Block::Prompts(items) => row(&items.iter().map(|x| format!("<p style=\"margin:0 0 8px;\"><span style=\"display:inline-block;background:{PANEL};border:1px solid {BORDER};padding:10px 14px;font-size:14px;line-height:21px;color:{INK};\">{}</span></p>", esc(x))).collect::<String>(), 14),
            Block::Button { label: text, url, secondary } => {
                let second = secondary
                    .as_ref()
                    .map(|(text, url)| format!("<p style=\"margin:14px 0 0;font-size:14px;line-height:20px;\"><a href=\"{}\" style=\"color:{INK};text-decoration:underline;text-underline-offset:2px;\">{}</a></p>", esc(&tag(url, s, app)), esc(text)))
                    .unwrap_or_default();
                row(&format!(
                    "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td style=\"background:{INK};\"><a href=\"{}\" style=\"display:inline-block;padding:15px 26px;font-family:{FONT};font-size:14px;font-weight:700;letter-spacing:0.04em;text-transform:uppercase;color:#FFFFFF;text-decoration:none;\">{}</a></td></tr></table>{second}",
                    esc(&tag(url, s, app)),
                    esc(text)
                ), 30)
            }
        }
    };

    let block_text = |b: &Block| -> Vec<String> {
        let mut out: Vec<String> = match b {
            Block::Lead(text) | Block::P(text) => vec![t(text)],
            Block::Stat {
                value, label: text, ..
            } => vec![format!("{value} {}", t(text))],
            Block::Receipt { title, rows } => std::iter::once(title.clone())
                .chain(rows.iter().map(|(k, v)| format!("{k}: {v}")))
                .collect(),
            Block::Checklist(items) => items
                .iter()
                .map(|(title, text)| format!("[ ] {}: {}", t(title), t(text)))
                .collect(),
            Block::Ol(items) => items
                .iter()
                .enumerate()
                .map(|(i, x)| format!("{}. {}", i + 1, t(x)))
                .collect(),
            Block::List(items) => items.iter().map(|x| format!("- {}", t(x))).collect(),
            Block::Prompts(items) => items.iter().map(|x| format!("\"{x}\"")).collect(),
            Block::Button {
                label: text,
                url,
                secondary,
            } => {
                let mut lines = vec![format!("{text}: {}", tag(url, s, app))];
                if let Some((text, url)) = secondary {
                    lines.push(format!("{text}: {}", tag(url, s, app)));
                }
                lines
            }
        };
        out.push(String::new());
        out
    };

    let head = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light\"><title>{}</title></head><body style=\"margin:0;padding:0;background:#FFFFFF;\"><div style=\"display:none;max-height:0;overflow:hidden;opacity:0;\">{}{pad}</div><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"background:#FFFFFF;\"><tr><td align=\"center\" style=\"padding:28px 16px;\"><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:520px;font-family:{FONT};\">",
        esc(&m.subject),
        esc(&m.preheader)
    );
    let flink = |text: &str, url: &str| {
        format!(
            "<a href=\"{}\" style=\"color:{FG3};\">{text}</a>",
            esc(&tag(url, s, app))
        )
    };
    let foot = format!(
        "<tr><td style=\"border-top:1px solid {BORDER};padding:18px 0 0;font-size:12px;line-height:18px;color:{FG3};\">{} If you'd rather not get these emails, <a href=\"{}\" style=\"color:{FG3};\">unsubscribe</a> or change your <a href=\"{}\" style=\"color:{FG3};\">email preferences</a>.<br><br>FullRevenue | {} | {}</td></tr></table></td></tr></table></body></html>",
        esc(&reason),
        esc(&c.unsubscribe_url),
        esc(&prefs),
        flink(
            "Docs",
            &format!("{REPO}/blob/main/apps/site-rust/static/docs.md")
        ),
        flink("GitHub", REPO),
    );
    let questions = format!("{REPO}/issues");
    let html = format!(
        "{head}<tr><td style=\"padding:0 0 28px;\"><a href=\"{}\" style=\"font-family:{FONT};font-size:18px;font-weight:700;letter-spacing:-0.02em;color:{INK};text-decoration:none;\">FullRevenue<span style=\"color:{GOLD};\">.</span></a></td></tr>{}{}<tr><td style=\"padding:0 0 22px;font-size:14px;line-height:22px;color:{FG2};\"><strong style=\"color:{INK};\">Questions?</strong> Ask on <a href=\"{}\" style=\"color:{INK};text-decoration:underline;\">GitHub</a>. A person on our team reads every question.</td></tr>{foot}",
        esc(&tag(&format!("{app}/"), s, app)),
        m.heading
            .as_ref()
            .map(|heading| format!("<tr><td style=\"padding:0 0 16px;\"><h1 style=\"margin:0;font-size:28px;line-height:34px;font-weight:700;letter-spacing:-0.03em;color:{INK};\">{}</h1></td></tr>", esc(heading)))
            .unwrap_or_default(),
        m.blocks.iter().map(block).collect::<String>(),
        esc(&questions),
    );

    let mut text: Vec<String> = Vec::new();
    if let Some(heading) = &m.heading {
        text.push(heading.clone());
        text.push(String::new());
    }
    for b in &m.blocks {
        text.extend(block_text(b));
    }
    text.push(format!(
        "Questions? Ask on GitHub ({questions}). A person on our team reads every question."
    ));
    text.push(String::new());
    text.push("--".to_owned());
    text.push(reason);
    text.push(format!("Email preferences: {prefs}"));
    text.push(format!("Unsubscribe: {}", c.unsubscribe_url));
    Rendered {
        subject: m.subject,
        text: text.join("\n"),
        html,
    }
}

/// `plain`: values other people control (project, inviter and product names, SDK strings) lose
/// web addresses and the characters the copy's markup uses, so a project called
/// `[Sign in](https://evil.example)` can never become a link in our email.
fn plain(value: Option<&str>) -> Option<String> {
    let value = value?;
    let stripped = URLS.replace_all(value, "");
    let stripped = MARKUP.replace_all(&stripped, "");
    let collapsed = SPACES.replace_all(&stripped, " ");
    let trimmed: String = collapsed.trim().chars().take(80).collect();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// `journeyEmail`: the email for one step.
pub fn journey_email(c: &JourneyCtx) -> Rendered {
    let safe = JourneyCtx {
        first: plain(c.first.as_deref()),
        project_name: plain(c.project_name.as_deref()),
        inviter: plain(c.inviter.as_deref()),
        sdk: c.sdk.as_ref().map(|sdk| SdkCtx {
            platform: plain(Some(&sdk.platform)).unwrap_or_default(),
            version: plain(Some(&sdk.version)).unwrap_or_default(),
        }),
        sale: c.sale.as_ref().map(|sale| SaleCtx {
            product: plain(Some(&sale.product)).unwrap_or_else(|| "a product".to_owned()),
            amount: plain(sale.amount.as_deref()),
            country: plain(sale.country.as_deref()),
            existing: sale.existing,
        }),
        ..c.clone()
    };
    let mail = email_of(&safe);
    render(&safe, mail)
}
