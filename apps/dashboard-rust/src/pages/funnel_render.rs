//! The hosted funnel page renderer, ported from `packages/core/src/funnels/render.ts` for the
//! builder's live preview. It produces the same HTML document inside the preview iframe.

use std::collections::HashMap;

use crate::pages::funnel_lib::{FunnelDoc, FunnelStep, FunnelTheme, PageLook, PagePackage};

fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn color(value: &str, fallback: &str) -> String {
    if value.len() == 7
        && value.starts_with('#')
        && value.chars().skip(1).all(|ch| ch.is_ascii_hexdigit())
    {
        value.to_string()
    } else {
        fallback.to_string()
    }
}

fn parse_hex(value: &str) -> [i64; 3] {
    [1, 3, 5].map(|index| i64::from_str_radix(&value[index..index + 2], 16).unwrap_or(0))
}

fn mix(a: &str, b: &str, t: f64) -> String {
    let [x, y] = [parse_hex(a), parse_hex(b)];
    format!(
        "#{}",
        x.iter()
            .zip(y.iter())
            .map(|(a, b)| format!(
                "{:02x}",
                ((*a as f64) * (1.0 - t) + (*b as f64) * t).round() as i64
            ))
            .collect::<String>()
    )
}

const CSS: &str = r#":root{--bg:__BG__;--fg:__FG__;--fg2:__FG2__;--fg3:__FG3__;--line:__LINE__;--soft:__SOFT__;--ac:__AC__;--bt:__BT__;--r:__R__px}
*{box-sizing:border-box}html,body{margin:0;background:var(--bg);color:var(--fg)}
body{font:500 16px/1.5 Manrope,-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;-webkit-font-smoothing:antialiased;min-height:100vh;display:flex;flex-direction:column}
.wrap{width:100%;max-width:480px;margin:0 auto;padding:16px 20px 32px;flex:1;display:flex;flex-direction:column}
.top{display:flex;align-items:center;gap:12px;min-height:40px}
.brand{display:flex;align-items:center;gap:8px;font-weight:700;font-size:15px;letter-spacing:-.01em}.brand img{height:28px;width:auto;display:block}
.back{border:0;background:none;color:var(--fg2);font:inherit;font-size:14px;cursor:pointer;padding:8px 0;margin-left:auto;visibility:hidden}
.sr{position:absolute;left:-9999px;width:1px;height:1px;overflow:hidden}.fine.left{text-align:left;margin-top:20px}.cta.gap{margin-top:24px}section.msg{padding-top:40px}
.bar{height:3px;background:var(--line);margin:12px 0 28px}.bar i{display:block;width:0;height:100%;background:var(--ac);transition:width .25s}
section{display:none;flex-direction:column;flex:1}section.on{display:flex}
h1{font-size:28px;line-height:1.18;letter-spacing:-.03em;margin:0 0 10px;font-weight:700}
.sub{color:var(--fg2);margin:0 0 24px;font-size:16px}
.opts{display:flex;flex-direction:column;gap:10px;margin-bottom:24px}
.opt{display:flex;align-items:center;gap:12px;width:100%;text-align:left;padding:16px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg);color:var(--fg);font:inherit;font-weight:600;cursor:pointer}
.opt:hover{border-color:var(--fg3)}.opt[aria-pressed=true],.opt[aria-checked=true]{border-color:var(--ac);background:var(--soft);box-shadow:inset 0 0 0 1px var(--ac)}
.cta{margin-top:auto;display:block;width:100%;padding:16px;border:0;border-radius:var(--r);background:var(--ac);color:var(--bt);font:inherit;font-weight:700;font-size:15px;letter-spacing:.02em;cursor:pointer;text-align:center;text-decoration:none}
.cta[disabled]{opacity:.45;cursor:default}.cta.ghost{background:none;color:var(--fg);border:1px solid var(--line);margin-top:10px}
input.in{width:100%;padding:15px 14px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg);color:var(--fg);font:inherit;margin-bottom:8px}
input.in:focus,.opt:focus-visible,.cta:focus-visible,.pkg:focus-visible{outline:2px solid var(--ac);outline-offset:2px}
.err{color:#C2410C;font-size:14px;min-height:20px;margin:0 0 12px}.ok{color:#5F822B;font-size:14px;min-height:20px;margin:0 0 12px}
.img{width:100%;border-radius:var(--r);margin-bottom:20px;display:block}
.body{color:var(--fg2);margin:0 0 24px;white-space:pre-line}
ul.feat{list-style:none;padding:0;margin:0 0 20px}ul.feat li{padding:6px 0 6px 28px;position:relative}ul.feat li:before{content:"";position:absolute;left:2px;top:11px;width:12px;height:7px;border-left:2px solid var(--ac);border-bottom:2px solid var(--ac);transform:rotate(-45deg)}
.pkgs{display:flex;flex-direction:column;gap:10px;margin-bottom:16px}
.pkg{display:grid;grid-template-columns:20px 1fr auto;gap:12px;align-items:center;padding:16px;border:1px solid var(--line);border-radius:var(--r);cursor:pointer;background:var(--bg);color:var(--fg);font:inherit;text-align:left;width:100%}
.pkg .dot{width:18px;height:18px;border:1.5px solid var(--fg3);border-radius:50%}.pkg[aria-checked=true] .dot{border:5px solid var(--ac)}
.pkg b{display:block;font-size:16px}.pkg small{display:block;color:var(--fg2);font-size:13px;line-height:1.4}.pkg .amt{font-weight:700;text-align:right}.pkg .amt small{font-weight:500}
.badge{display:inline-block;margin-left:6px;padding:1px 6px;font-size:11px;font-weight:700;letter-spacing:.04em;text-transform:uppercase;background:var(--ac);color:var(--bt);border-radius:calc(var(--r)/2)}
.code{display:flex;gap:8px;margin-bottom:4px}.code input{margin:0}.code button{flex:none;padding:0 16px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg);color:var(--fg);font:inherit;font-weight:600;cursor:pointer}
details{margin-bottom:12px}summary{cursor:pointer;color:var(--fg2);font-size:14px;padding:4px 0 10px}
.fine{color:var(--fg3);font-size:12px;line-height:1.5;text-align:center;margin:12px 0 0}
.note{border:1px solid var(--line);border-radius:var(--r);padding:12px 14px;font-size:14px;color:var(--fg2);margin-bottom:20px}
.stores{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-top:10px}.stores .cta{margin:0;font-size:14px;padding:13px}
.link{word-break:break-all;font:12px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--fg2);margin:16px 0 0}
footer{max-width:480px;margin:0 auto;padding:0 20px 24px;color:var(--fg3);font-size:12px;display:flex;gap:14px;flex-wrap:wrap;justify-content:center}footer a{color:var(--fg3)}
.spin{width:28px;height:28px;border:3px solid var(--line);border-top-color:var(--ac);border-radius:50%;animation:s 1s linear infinite;margin:8px 0 20px}@keyframes s{to{transform:rotate(360deg)}}
@media (prefers-reduced-motion:reduce){*{transition:none!important;animation:none!important}}"#;

fn css(theme: &FunnelTheme) -> String {
    let background = color(&theme.background, "#FFFFFF");
    let fg = color(&theme.text, "#0A0A0A");
    let accent = color(&theme.accent, "#0A0A0A");
    let button_text = color(&theme.button_text, "#FFFFFF");
    let radius = theme.corner_radius.clamp(0.0, 24.0);
    CSS.replace("__BG__", &background)
        .replace("__FG__", &fg)
        .replace("__FG2__", &mix(&fg, &background, 0.35))
        .replace("__FG3__", &mix(&fg, &background, 0.5))
        .replace("__LINE__", &mix(&fg, &background, 0.85))
        .replace("__SOFT__", &mix(&accent, &background, 0.92))
        .replace("__AC__", &accent)
        .replace("__BT__", &button_text)
        .replace("__R__", &format!("{radius}"))
}

fn head(step: &FunnelStep) -> String {
    let sub = step
        .subtitle
        .as_ref()
        .filter(|subtitle| !subtitle.is_empty())
        .map(|subtitle| format!("<p class=\"sub\">{}</p>", esc(subtitle)))
        .unwrap_or_default();
    format!("<h1>{}</h1>{}", esc(&step.title), sub)
}

fn step_html(
    step: &FunnelStep,
    index: usize,
    packages: &HashMap<String, Vec<PagePackage>>,
    active: bool,
) -> String {
    let class = if active { " class=\"on\"" } else { "" };
    let attrs = format!(
        "data-step=\"{}\" data-type=\"{}\" data-i=\"{}\" aria-label=\"{}\"",
        esc(&step.id),
        step.kind,
        index,
        esc(&step.title)
    );
    let sub = head(step);
    let body = match step.kind.as_str() {
        "question" => {
            let role = if step.multiple {
                ""
            } else {
                " role=\"radiogroup\""
            };
            let options = step
                .options
                .iter()
                .map(|option| {
                    format!(
                        "<button type=\"button\" class=\"opt\" data-opt=\"{}\" data-next=\"{}\" {}>{}</button>",
                        esc(&option.id),
                        esc(option.next.as_deref().unwrap_or("")),
                        if step.multiple { "aria-pressed=\"false\"" } else { "role=\"radio\" aria-checked=\"false\"" },
                        esc(&option.label)
                    )
                })
                .collect::<String>();
            let cta = if step.multiple {
                format!(
                    "<button type=\"button\" class=\"cta\" data-continue disabled>{}</button>",
                    esc(step.button_label.as_deref().unwrap_or("Continue"))
                )
            } else {
                String::new()
            };
            format!("<section {attrs}{class}>{sub}<div class=\"opts\"{role} aria-label=\"{}\">{options}</div>{cta}</section>", esc(&step.title))
        }
        "info" => {
            let image = step
                .image_url
                .as_ref()
                .filter(|url| url.starts_with("https://"))
                .map(|url| format!("<img class=\"img\" src=\"{}\" alt=\"\">", esc(url)))
                .unwrap_or_default();
            let body = step
                .body
                .as_ref()
                .filter(|body| !body.is_empty())
                .map(|body| format!("<p class=\"body\">{}</p>", esc(body)))
                .unwrap_or_default();
            format!("<section {attrs}{class}>{image}{sub}{body}<button type=\"button\" class=\"cta\" data-continue>{}</button></section>", esc(step.button_label.as_deref().unwrap_or("Continue")))
        }
        "email" => {
            format!(
                "<section {attrs}{class}>{sub}<label class=\"sr\" for=\"email-{}\">Email</label><input class=\"in\" id=\"email-{}\" type=\"email\" autocomplete=\"email\" inputmode=\"email\" placeholder=\"{}\" data-email{}><p class=\"err\" data-err role=\"alert\"></p><button type=\"button\" class=\"cta\" data-continue>{}</button></section>",
                esc(&step.id),
                esc(&step.id),
                esc(step.placeholder.as_deref().unwrap_or("you@example.com")),
                if step.required.unwrap_or(true) { " required" } else { "" },
                esc(step.button_label.as_deref().unwrap_or("Continue"))
            )
        }
        "paywall" => {
            let list = packages
                .get(step.offering.as_deref().unwrap_or(""))
                .cloned()
                .unwrap_or_default();
            let first = list
                .iter()
                .find(|package| Some(&package.id) == step.highlight_package.as_ref())
                .or_else(|| list.first());
            let features = if step.features.is_empty() {
                String::new()
            } else {
                format!(
                    "<ul class=\"feat\">{}</ul>",
                    step.features
                        .iter()
                        .map(|feature| format!("<li>{}</li>", esc(feature)))
                        .collect::<String>()
                )
            };
            let cards = if list.is_empty() {
                "<p class=\"note\">No web products in this offering yet. Add a web product to the offering to sell it here.</p>".to_string()
            } else {
                format!(
                    "<div class=\"pkgs\" role=\"radiogroup\" aria-label=\"Plans\">{}</div>",
                    list.iter()
                        .map(|package| {
                            let badge = package.badge.as_ref().map(|badge| format!("<span class=\"badge\">{}</span>", esc(badge))).unwrap_or_default();
                            let amount = format!("{}<small>{}</small>", esc(&package.price), esc(&package.period));
                            format!(
                                "<button type=\"button\" class=\"pkg\" role=\"radio\" data-pkg=\"{}\" aria-checked=\"{}\"><span class=\"dot\"></span><span><b>{}{}</b><small>{}</small></span><span class=\"amt\">{}</span></button>",
                                esc(&package.id),
                                first.map(|first| first.id == package.id).unwrap_or(false),
                                esc(&package.name),
                                badge,
                                esc(&package.detail),
                                amount,
                            )
                        })
                        .collect::<String>()
                )
            };
            let code = if step.allow_codes.unwrap_or(false) {
                "<details><summary>Have a discount code?</summary><div class=\"code\"><input class=\"in\" data-code autocomplete=\"off\" aria-label=\"Discount code\" placeholder=\"CODE\"><button type=\"button\" data-apply>Apply</button></div><p class=\"ok\" data-code-msg role=\"status\"></p></details>".to_string()
            } else {
                String::new()
            };
            format!(
                "<section {attrs}{class}>{sub}{features}{cards}{code}<p class=\"err\" data-err role=\"alert\"></p><button type=\"button\" class=\"cta\" data-checkout{}>{}</button><p class=\"fine\">Payments are processed securely by Stripe.</p></section>",
                if list.is_empty() { " disabled" } else { "" },
                esc(step.button_label.as_deref().unwrap_or("Continue"))
            )
        }
        _ => {
            let body = step
                .body
                .as_ref()
                .filter(|body| !body.is_empty())
                .map(|body| format!("<p class=\"body\">{}</p>", esc(body)))
                .unwrap_or_default();
            format!("<section {attrs}{class}>{sub}{body}<a class=\"cta\" href=\"#\" data-noop>Open the app</a></section>")
        }
    };
    body
}

pub fn render_funnel_page(
    document: &FunnelDoc,
    look: &PageLook,
    packages: &HashMap<String, Vec<PagePackage>>,
    start_step: Option<&str>,
) -> String {
    let app_name = if look.app_name.is_empty() {
        "Your app"
    } else {
        &look.app_name
    };
    let brand = format!("<div class=\"brand\">{}</div>", esc(app_name));
    let active_index = start_step
        .and_then(|id| document.steps.iter().position(|step| step.id == id))
        .unwrap_or(0);
    let payable = document
        .steps
        .iter()
        .filter(|step| step.kind != "success")
        .count()
        .max(1);
    let width = ((active_index + 1) * 100 / payable).min(100);
    let sections = document
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| step_html(step, index, packages, index == active_index))
        .collect::<String>();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{}</title><style>{}</style></head><body><main class=\"wrap\"><div class=\"top\">{}{}</div><div class=\"bar\" aria-hidden=\"true\"><i style=\"width:{width}%\"></i></div>{sections}</main></body></html>",
        esc(app_name),
        css(&document.theme),
        brand,
        "<button type=\"button\" class=\"back\">Back</button>"
    )
}
