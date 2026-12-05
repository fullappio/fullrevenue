//! The dashboard's icons, copied from `apps/dashboard/src/components/icons.tsx`.
//! `Icon` renders the same 16×16 stroke paths with `class="i"` (plus the chevron/updown variants);
//! `Mark` is the FullRevenue mark, an R whose leg is finished by the gold dot.

use leptos::prelude::*;

const ICONS: &[(&str, &str)] = &[
    (
        "overview",
        r#"<rect x="2" y="2" width="5" height="5" /><rect x="9" y="2" width="5" height="5" /><rect x="2" y="9" width="5" height="5" /><rect x="9" y="9" width="5" height="5" />"#,
    ),
    (
        "analytics",
        r#"<path d="M2 13.5h12M4.5 11V8M8 11V4.5M11.5 11V6.5" />"#,
    ),
    (
        "customers",
        r#"<circle cx="8" cy="5.5" r="2.5" /><path d="M3 14c.7-2.4 2.7-3.8 5-3.8s4.3 1.4 5 3.8" />"#,
    ),
    (
        "catalog",
        r#"<path d="M2 5l6-3 6 3-6 3-6-3zM2 8l6 3 6-3M2 11l6 3 6-3" />"#,
    ),
    (
        "paywalls",
        r#"<rect x="4" y="1.5" width="8" height="13" /><path d="M6.5 11.5h3" />"#,
    ),
    (
        "targeting",
        r#"<circle cx="8" cy="8" r="6" /><circle cx="8" cy="8" r="2.5" />"#,
    ),
    (
        "experiments",
        r#"<path d="M6 2v4.5L2.5 13a1 1 0 00.9 1.5h9.2a1 1 0 00.9-1.5L10 6.5V2M5 2h6" />"#,
    ),
    ("funnels", r#"<path d="M2 3h12l-4.5 5.5V13l-3 1.5v-6z" />"#),
    (
        "ads",
        r#"<path d="M2.5 6.5v3h2l4 3v-9l-4 3zM11 5.5a3.5 3.5 0 010 5" />"#,
    ),
    (
        "lifecycle",
        r#"<path d="M13.5 8A5.5 5.5 0 113 5.2M3 2v3.2h3.2" />"#,
    ),
    (
        "auth",
        r#"<path d="M8 1.5l5 2v4c0 3.2-2.2 5.6-5 7-2.8-1.4-5-3.8-5-7v-4z" />"#,
    ),
    (
        "apps",
        r#"<rect x="2" y="2" width="5" height="5" /><rect x="9" y="2" width="5" height="5" /><rect x="2" y="9" width="5" height="5" /><path d="M11.5 9v5M9 11.5h5" />"#,
    ),
    (
        "web",
        r#"<circle cx="8" cy="8" r="6" /><path d="M2 8h12M8 2c2 2 2 10 0 12M8 2c-2 2-2 10 0 12" />"#,
    ),
    (
        "key",
        r#"<circle cx="5.5" cy="8" r="3" /><path d="M8.5 8h6M12.5 8v2.5" />"#,
    ),
    (
        "integrations",
        r#"<path d="M6 3H3v3M10 3h3v3M6 13H3v-3M10 13h3v-3" /><rect x="6" y="6" width="4" height="4" />"#,
    ),
    (
        "settings",
        r#"<circle cx="8" cy="8" r="2" /><path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4" />"#,
    ),
    ("chev", r#"<path d="M6 4l4 4-4 4" />"#),
    ("updown", r#"<path d="M5 6l3-3 3 3M5 10l3 3 3-3" />"#),
    (
        "search",
        r#"<circle cx="7" cy="7" r="4.5" /><path d="M10.5 10.5L14 14" />"#,
    ),
    (
        "docs",
        r#"<path d="M3 2.5h7l3 3v8H3z" /><path d="M10 2.5v3h3" />"#,
    ),
    (
        "bell",
        r#"<path d="M4 11V7a4 4 0 118 0v4l1 1.5H3zM6.5 14h3" />"#,
    ),
    (
        "moon",
        r#"<path d="M13 9.5A5.5 5.5 0 016.5 3 5.5 5.5 0 1013 9.5z" />"#,
    ),
    (
        "spark",
        r#"<path d="M8 2l1.3 3.2L12.5 6.5 9.3 7.8 8 11 6.7 7.8 3.5 6.5 6.7 5.2z" />"#,
    ),
    ("plus", r#"<path d="M8 3v10M3 8h10" />"#),
    (
        "layers",
        r#"<path d="M8 2l6 3-6 3-6-3 6-3zM2 8l6 3 6-3M2 11l6 3 6-3" />"#,
    ),
    (
        "code",
        r#"<path d="M5.5 4.5L2 8l3.5 3.5M10.5 4.5L14 8l-3.5 3.5" />"#,
    ),
    (
        "globe",
        r#"<circle cx="8" cy="8" r="6" /><path d="M2 8h12M8 2c2 2 2 10 0 12M8 2c-2 2-2 10 0 12" />"#,
    ),
    (
        "phone",
        r#"<rect x="4.5" y="1.5" width="7" height="13" /><path d="M7 12.5h2" />"#,
    ),
    (
        "warn",
        r#"<path d="M8 2l6.5 11.5h-13zM8 6.5v3.5M8 12v.01" />"#,
    ),
    (
        "copy",
        r#"<rect x="5" y="5" width="8.5" height="8.5" /><path d="M3 10.5V2.5h8" />"#,
    ),
    ("close", r#"<path d="M4 4l8 8M12 4l-8 8" />"#),
    ("menu", r#"<path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" />"#),
    (
        "trash",
        r#"<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.5 9h6l.5-9" />"#,
    ),
    (
        "logout",
        r#"<path d="M6 3H3v10h3M10 5l3 3-3 3M13 8H6.5" />"#,
    ),
    ("arrow", r#"<path d="M3 8h10M9 4l4 4-4 4" />"#),
    ("check", r#"<path d="M3.5 8.5l3 3 6-7" />"#),
    (
        "dollar",
        r#"<path d="M8 2v12M11 4.5H6.5a2 2 0 000 4h3a2 2 0 010 4H5" />"#,
    ),
    (
        "hourglass",
        r#"<path d="M5 2h6M5 14h6M6 2c0 4 4 4 4 6s-4 2-4 6M10 2c0 4-4 4-4 6" />"#,
    ),
    (
        "box",
        r#"<rect x="2.5" y="3.5" width="11" height="10" /><path d="M2.5 6.5h11" />"#,
    ),
    (
        "userplus",
        r#"<circle cx="7" cy="5.5" r="2.5" /><path d="M2 14c.7-2.4 2.7-3.8 5-3.8M12 9v5M9.5 11.5h5" />"#,
    ),
    (
        "refresh",
        r#"<path d="M13.5 8A5.5 5.5 0 113 5.2M3 2v3.2h3.2" />"#,
    ),
    (
        "grip",
        r#"<circle cx="6" cy="4" r=".5" /><circle cx="10" cy="4" r=".5" /><circle cx="6" cy="8" r=".5" /><circle cx="10" cy="8" r=".5" /><circle cx="6" cy="12" r=".5" /><circle cx="10" cy="12" r=".5" />"#,
    ),
    (
        "eye",
        r#"<path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z" /><circle cx="8" cy="8" r="2" />"#,
    ),
    (
        "eyeoff",
        r#"<path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z" /><path d="M2.5 2.5l11 11" />"#,
    ),
    (
        "apple",
        r#"<path d="M10.5 1.5c0 1.4-1.1 2.6-2.4 2.6 0-1.4 1.1-2.6 2.4-2.6zM12.9 11c-.5 1.2-1.3 2.7-2.4 2.7-.9 0-1.1-.6-2.3-.6s-1.5.6-2.3.6c-1.1 0-2.2-1.8-2.7-3.2-.8-2.3-.3-5 1.9-5.3.9-.1 1.7.6 2.2.6s1.4-.7 2.5-.6c.5 0 1.9.2 2.6 1.4-2.1 1.2-1.7 4 .5 4.4z" />"#,
    ),
    ("play", r#"<path d="M3.5 2l9.5 6-9.5 6z" />"#),
    (
        "flask",
        r#"<path d="M6 2v4.5L2.5 13a1 1 0 00.9 1.5h9.2a1 1 0 00.9-1.5L10 6.5V2M5 2h6M4.5 10h7" />"#,
    ),
    ("edit", r#"<path d="M10.5 2.5l3 3L6 13H3v-3z" />"#),
    ("send", r#"<path d="M14 2L7 9M14 2l-4.5 12L7 9 2 6.5z" />"#),
    (
        "undo",
        r#"<path d="M5.5 3.5L2.5 6.5l3 3M2.5 6.5h7a4 4 0 010 8h-3" />"#,
    ),
    (
        "redo",
        r#"<path d="M10.5 3.5l3 3-3 3M13.5 6.5h-7a4 4 0 000 8h3" />"#,
    ),
    (
        "shield",
        r#"<path d="M8 1.5l5 2v4c0 3.2-2.2 5.6-5 7-2.8-1.4-5-3.8-5-7v-4zM5.8 8l1.6 1.6 3-3.2" />"#,
    ),
    (
        "user",
        r#"<circle cx="8" cy="5" r="2.75" /><path d="M2.5 14.5c.6-2.8 2.8-4.5 5.5-4.5s4.9 1.7 5.5 4.5" />"#,
    ),
    (
        "palette",
        r#"<path d="M8 1.5a6.5 6.5 0 100 13c.8 0 1.2-.6 1-1.3-.3-.9.3-1.7 1.2-1.7h1.6a2.7 2.7 0 002.7-2.7A7.3 7.3 0 008 1.5z" /><circle cx="5" cy="7" r=".6" /><circle cx="8" cy="4.8" r=".6" /><circle cx="11" cy="7" r=".6" />"#,
    ),
    (
        "sun",
        r#"<circle cx="8" cy="8" r="3" /><path d="M8 1v1.5M8 13.5V15M1 8h1.5M13.5 8H15M3 3l1 1M12 12l1 1M3 13l1-1M12 4l1-1" />"#,
    ),
    (
        "monitor",
        r#"<rect x="1.5" y="2.5" width="13" height="9" /><path d="M5.5 14.5h5M8 11.5v3" />"#,
    ),
    ("back", r#"<path d="M13 8H3M7 4L3 8l4 4" />"#),
    ("up", r#"<path d="M4 10l4-4 4 4" />"#),
    ("down", r#"<path d="M4 6l4 4 4-4" />"#),
    (
        "calendar",
        r#"<rect x="2" y="3" width="12" height="11" /><path d="M2 6.5h12M5 1.5v3M11 1.5v3" />"#,
    ),
    (
        "download",
        r#"<path d="M8 2v8M4.5 6.5L8 10l3.5-3.5M2.5 11v2.5h11V11" />"#,
    ),
    (
        "more",
        r#"<circle cx="3.5" cy="8" r=".6" /><circle cx="8" cy="8" r=".6" /><circle cx="12.5" cy="8" r=".6" />"#,
    ),
    (
        "duplicate",
        r#"<rect x="5" y="5" width="8.5" height="8.5" /><path d="M3 10.5V2.5h8M9.25 7.5v4M7.25 9.5h4" />"#,
    ),
    (
        "archive",
        r#"<rect x="2" y="3" width="12" height="3" /><path d="M3 6v7.5h10V6M6.5 9h3" />"#,
    ),
    (
        "link",
        r#"<path d="M7 9a2.5 2.5 0 003.5 0l2.5-2.5a2.5 2.5 0 00-3.5-3.5L8.8 3.7M9 7a2.5 2.5 0 00-3.5 0L3 9.5A2.5 2.5 0 006.5 13l.7-.7" />"#,
    ),
];

fn paths(name: &str) -> &'static str {
    ICONS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, paths)| *paths)
        .unwrap_or("")
}

/// A 16×16 stroke icon. `class` is `i` by default; the sidebar chevron uses `i chev`.
#[component]
pub fn Icon(name: &'static str, #[prop(default = "i")] class: &'static str) -> impl IntoView {
    view! { <svg class=class viewBox="0 0 16 16" aria-hidden="true" inner_html=paths(name)></svg> }
}

/// The FullRevenue mark: an R whose leg is finished by the gold dot.
#[component]
pub fn Mark(#[prop(default = 26)] size: u32) -> impl IntoView {
    view! {
        <svg width=size height=size viewBox="0 0 32 32" aria-label="FullRevenue" role="img">
            <rect width="32" height="32" fill="#0A0A0A" />
            <g transform="translate(4.4 4) scale(.75)">
                <path
                    d="M8.5 25.5V6.5h7.2a5.5 5.5 0 010 11H8.5M14.6 17.5l2.2 2.6"
                    fill="none"
                    stroke="#FAFAFA"
                    stroke-width="3.4"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                />
                <circle cx="22" cy="23.6" r="3.2" fill="#F7B500" />
            </g>
        </svg>
    }
}
