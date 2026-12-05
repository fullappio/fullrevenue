//! The small Markdown renderer for experiment notes, ported from
//! `apps/dashboard/src/pages/experiments/Markdown.tsx`. It builds escaped HTML only.

use leptos::prelude::*;

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn starts_https(link: &str) -> bool {
    link.starts_with("http://")
        || link.starts_with("https://")
        || (link.starts_with('/') && !link.starts_with("//") && !link.starts_with("/\\"))
}

fn inline(text: &str) -> String {
    let chars = text.chars().collect::<Vec<_>>();
    let mut out = String::new();
    let mut i = 0;
    let mut plain = String::new();
    let flush = |out: &mut String, plain: &mut String| {
        if !plain.is_empty() {
            out.push_str(&esc(plain));
            plain.clear();
        }
    };
    while i < chars.len() {
        if chars[i] == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|ch| *ch == '`') {
                let end = i + 1 + end;
                flush(&mut out, &mut plain);
                out.push_str("<code>");
                out.push_str(&esc(&chars[i + 1..end].iter().collect::<String>()));
                out.push_str("</code>");
                i = end + 1;
                continue;
            }
        }
        if chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
            if let Some(end) = (i + 2..chars.len().saturating_sub(1))
                .find(|index| chars[*index] == '*' && chars.get(index + 1) == Some(&'*'))
            {
                flush(&mut out, &mut plain);
                out.push_str("<strong>");
                out.push_str(&inline(&chars[i + 2..end].iter().collect::<String>()));
                out.push_str("</strong>");
                i = end + 2;
                continue;
            }
        }
        if chars[i] == '*' && chars.get(i + 1).is_some_and(|ch| !ch.is_whitespace()) {
            if let Some(end) = (i + 1..chars.len()).find(|index| chars[*index] == '*') {
                if end > i + 1 {
                    flush(&mut out, &mut plain);
                    out.push_str("<em>");
                    out.push_str(&inline(&chars[i + 1..end].iter().collect::<String>()));
                    out.push_str("</em>");
                    i = end + 1;
                    continue;
                }
            }
        }
        if chars[i] == '[' {
            if let Some(close) = (i + 1..chars.len()).find(|index| chars[*index] == ']') {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = (close + 2..chars.len()).find(|index| chars[*index] == ')') {
                        let label = chars[i + 1..close].iter().collect::<String>();
                        let href = chars[close + 2..end].iter().collect::<String>();
                        if starts_https(&href) {
                            flush(&mut out, &mut plain);
                            out.push_str(&format!(
                                "<a href=\"{}\"{}>{}</a>",
                                esc(&href),
                                if href.starts_with('/') {
                                    ""
                                } else {
                                    " target=\"_blank\" rel=\"noreferrer\""
                                },
                                esc(&label)
                            ));
                        } else {
                            plain.push_str(&chars[i..=end].iter().collect::<String>());
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        plain.push(chars[i]);
        i += 1;
    }
    flush(&mut out, &mut plain);
    out
}

pub fn markdown_html(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut blocks = String::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut list: Option<(bool, Vec<String>)> = None;
    fn flush(
        blocks: &mut String,
        paragraph: &mut Vec<String>,
        list: &mut Option<(bool, Vec<String>)>,
    ) {
        if !paragraph.is_empty() {
            blocks.push_str("<p>");
            blocks.push_str(&inline(&paragraph.join(" ")));
            blocks.push_str("</p>");
            paragraph.clear();
        }
        if let Some((ordered, items)) = list.take() {
            let tag = if ordered { "ol" } else { "ul" };
            blocks.push('<');
            blocks.push_str(tag);
            blocks.push('>');
            for item in items {
                blocks.push_str("<li>");
                blocks.push_str(&inline(&item));
                blocks.push_str("</li>");
            }
            blocks.push_str("</");
            blocks.push_str(tag);
            blocks.push('>');
        }
    }
    for raw in text.split('\n') {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut blocks, &mut paragraph, &mut list);
            continue;
        }
        let heading = line.trim_start_matches('#').len() != line.len() && line.starts_with('#');
        if heading {
            let hashes = line.chars().take_while(|ch| *ch == '#').count();
            if hashes <= 3 {
                if let Some(heading_text) = line[hashes..].strip_prefix(' ') {
                    flush(&mut blocks, &mut paragraph, &mut list);
                    let tag = format!("h{}", hashes + 2);
                    blocks.push_str(&format!("<{tag}>{}</{tag}>", inline(heading_text)));
                    continue;
                }
            }
        }
        let bullet = line.trim_start().starts_with("- ") || line.trim_start().starts_with("* ");
        let ordered = line
            .trim_start()
            .split_once('.')
            .map(|(number, rest)| {
                number.chars().all(|ch| ch.is_ascii_digit()) && rest.starts_with(' ')
            })
            .unwrap_or(false)
            || line
                .trim_start()
                .split_once(')')
                .map(|(number, rest)| {
                    number.chars().all(|ch| ch.is_ascii_digit()) && rest.starts_with(' ')
                })
                .unwrap_or(false);
        if bullet || ordered {
            if !paragraph.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut list);
            }
            if list
                .as_ref()
                .map(|(kind, _)| *kind != ordered)
                .unwrap_or(false)
            {
                flush(&mut blocks, &mut paragraph, &mut list);
            }
            let item = if bullet {
                line.trim_start()
                    .trim_start_matches(['-', '*'])
                    .trim_start()
                    .to_string()
            } else {
                line.trim_start()
                    .split_once(['.', ')'])
                    .map(|(_, rest)| rest.trim_start().to_string())
                    .unwrap_or_default()
            };
            list.get_or_insert((ordered, Vec::new())).1.push(item);
            continue;
        }
        if list.is_some() {
            flush(&mut blocks, &mut paragraph, &mut list);
        }
        paragraph.push(trimmed.to_string());
    }
    flush(&mut blocks, &mut paragraph, &mut list);
    blocks
}

#[component]
pub fn Markdown(#[prop(into)] text: String) -> impl IntoView {
    view! { <div class="fr-md xp-md" inner_html=markdown_html(&text)></div> }
}
