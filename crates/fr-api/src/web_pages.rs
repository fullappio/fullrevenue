//! The hosted page renderer (port of `packages/core/src/funnels/render.ts`).
//!
//! One pure function from the funnel, the look, the packages and the URLs to a complete HTML
//! document with a small inline script. Every text is escaped, colours are validated hex and images
//! must be https.
//!
//! A port difference: `serde_json`'s map sorts object keys, so the `fr-data` JSON the page reads has
//! its members in a different order than JavaScript's insertion order. The page's behaviour and all
//! visible HTML are identical.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// `PageLook`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PageLook {
    pub(crate) app_name: String,
    pub(crate) logo_url: Option<String>,
    pub(crate) terms_url: Option<String>,
    pub(crate) privacy_url: Option<String>,
    pub(crate) support_email: Option<String>,
}

/// `PagePackage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PagePackage {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) price: String,
    pub(crate) period: String,
    pub(crate) detail: String,
    pub(crate) badge: Option<String>,
}

/// `PageSuccess`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PageSuccess {
    /// `paid`, `identified` or `processing`.
    pub(crate) status: String,
    pub(crate) redeem_url: Option<String>,
    pub(crate) deep_link: Option<String>,
    pub(crate) app_store_url: Option<String>,
    pub(crate) play_store_url: Option<String>,
}

/// `RenderInput.context`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RenderContext {
    pub(crate) project: Option<String>,
    pub(crate) slug: Option<String>,
    pub(crate) funnel_id: Option<String>,
    pub(crate) link_id: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) app_user_id: Option<String>,
    pub(crate) visitor_id: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) code: Option<String>,
    pub(crate) canceled: bool,
    pub(crate) query: BTreeMap<String, String>,
}

/// `RenderInput.urls`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RenderUrls {
    pub(crate) checkout: Option<String>,
    pub(crate) events: Option<String>,
    pub(crate) discount: Option<String>,
}

/// `RenderInput`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RenderInput {
    pub(crate) funnel: Value,
    pub(crate) look: PageLook,
    /// Packages by offering lookup key (`""` is the current offering).
    pub(crate) packages: BTreeMap<String, Vec<PagePackage>>,
    pub(crate) live: bool,
    pub(crate) start_step_id: Option<String>,
    pub(crate) urls: Option<RenderUrls>,
    pub(crate) context: Option<RenderContext>,
    pub(crate) success: Option<PageSuccess>,
    pub(crate) notice: Option<String>,
    pub(crate) nonce: Option<String>,
    pub(crate) title: Option<String>,
}

/// `esc`.
pub(crate) fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn hex_color(value: Option<&Value>, fallback: &str) -> String {
    match value.and_then(Value::as_str) {
        Some(text)
            if text.len() == 7
                && text.starts_with('#')
                && text[1..].chars().all(|c| c.is_ascii_hexdigit()) =>
        {
            text.to_owned()
        }
        _ => fallback.to_owned(),
    }
}

fn https_or_null(value: Option<&Value>) -> Option<String> {
    match value.and_then(Value::as_str) {
        Some(text)
            if text.starts_with("https://")
                && !text
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>')) =>
        {
            Some(text.to_owned())
        }
        _ => None,
    }
}

/// `scriptJson`: `<` and line separators escaped, so no text can close the tag.
fn script_json(value: &Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "null".to_owned())
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn mix(a: &str, b: &str, t: f64) -> String {
    let parse = |hex: &str| -> [i64; 3] {
        [1, 3, 5].map(|i| i64::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0))
    };
    let (x, y) = (parse(a), parse(b));
    let mut out = String::from("#");
    for i in 0..3 {
        let value = (x[i] as f64 * (1.0 - t) + y[i] as f64 * t).round() as i64;
        out.push_str(&format!("{value:02x}"));
    }
    out
}

/// The theme's validated colours, `DEFAULT_THEME` for missing ones.
struct Theme {
    background: String,
    text: String,
    accent: String,
    button_text: String,
    corner_radius: i64,
}

fn theme_of(theme: Option<&Value>) -> Theme {
    let object = theme.and_then(Value::as_object);
    let field = |key: &str| object.and_then(|object| object.get(key));
    Theme {
        background: hex_color(field("background"), "#FFFFFF"),
        text: hex_color(field("text"), "#0A0A0A"),
        accent: hex_color(field("accent"), "#0A0A0A"),
        button_text: hex_color(field("button_text"), "#FFFFFF"),
        corner_radius: field("corner_radius")
            .and_then(Value::as_f64)
            .map(|value| value as i64)
            .unwrap_or(0)
            .clamp(0, 24),
    }
}

fn css(t: &Theme) -> String {
    let bg = &t.background;
    let fg = &t.text;
    let ac = &t.accent;
    let bt = &t.button_text;
    let r = t.corner_radius;
    format!(
        ":root{{--bg:{bg};--fg:{fg};--fg2:{};--fg3:{};--line:{};--soft:{};--ac:{ac};--bt:{bt};--r:{r}px}}\n\
*{{box-sizing:border-box}}html,body{{margin:0;background:var(--bg);color:var(--fg)}}\n\
body{{font:500 16px/1.5 Manrope,-apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,Helvetica,Arial,sans-serif;-webkit-font-smoothing:antialiased;min-height:100vh;display:flex;flex-direction:column}}\n\
.wrap{{width:100%;max-width:480px;margin:0 auto;padding:16px 20px 32px;flex:1;display:flex;flex-direction:column}}\n\
.top{{display:flex;align-items:center;gap:12px;min-height:40px}}\n\
.brand{{display:flex;align-items:center;gap:8px;font-weight:700;font-size:15px;letter-spacing:-.01em}}.brand img{{height:28px;width:auto;display:block}}\n\
.back{{border:0;background:none;color:var(--fg2);font:inherit;font-size:14px;cursor:pointer;padding:8px 0;margin-left:auto;visibility:hidden}}\n\
.sr{{position:absolute;left:-9999px;width:1px;height:1px;overflow:hidden}}.fine.left{{text-align:left;margin-top:20px}}.cta.gap{{margin-top:24px}}section.msg{{padding-top:40px}}\n\
.bar{{height:3px;background:var(--line);margin:12px 0 28px}}.bar i{{display:block;width:0;height:100%;background:var(--ac);transition:width .25s}}\n\
section{{display:none;flex-direction:column;flex:1}}section.on{{display:flex}}\n\
h1{{font-size:28px;line-height:1.18;letter-spacing:-.03em;margin:0 0 10px;font-weight:700}}\n\
.sub{{color:var(--fg2);margin:0 0 24px;font-size:16px}}\n\
.opts{{display:flex;flex-direction:column;gap:10px;margin-bottom:24px}}\n\
.opt{{display:flex;align-items:center;gap:12px;width:100%;text-align:left;padding:16px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg);color:var(--fg);font:inherit;font-weight:600;cursor:pointer}}\n\
.opt:hover{{border-color:var(--fg3)}}.opt[aria-pressed=true],.opt[aria-checked=true]{{border-color:var(--ac);background:var(--soft);box-shadow:inset 0 0 0 1px var(--ac)}}\n\
.cta{{margin-top:auto;display:block;width:100%;padding:16px;border:0;border-radius:var(--r);background:var(--ac);color:var(--bt);font:inherit;font-weight:700;font-size:15px;letter-spacing:.02em;cursor:pointer;text-align:center;text-decoration:none}}\n\
.cta[disabled]{{opacity:.45;cursor:default}}.cta.ghost{{background:none;color:var(--fg);border:1px solid var(--line);margin-top:10px}}\n\
input.in{{width:100%;padding:15px 14px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg);color:var(--fg);font:inherit;margin-bottom:8px}}\n\
input.in:focus,.opt:focus-visible,.cta:focus-visible,.pkg:focus-visible{{outline:2px solid var(--ac);outline-offset:2px}}\n\
.err{{color:#C2410C;font-size:14px;min-height:20px;margin:0 0 12px}}.ok{{color:#5F822B;font-size:14px;min-height:20px;margin:0 0 12px}}\n\
.img{{width:100%;border-radius:var(--r);margin-bottom:20px;display:block}}\n\
.body{{color:var(--fg2);margin:0 0 24px;white-space:pre-line}}\n\
ul.feat{{list-style:none;padding:0;margin:0 0 20px}}ul.feat li{{padding:6px 0 6px 28px;position:relative}}ul.feat li:before{{content:\"\";position:absolute;left:2px;top:11px;width:12px;height:7px;border-left:2px solid var(--ac);border-bottom:2px solid var(--ac);transform:rotate(-45deg)}}\n\
.pkgs{{display:flex;flex-direction:column;gap:10px;margin-bottom:16px}}\n\
.pkg{{display:grid;grid-template-columns:20px 1fr auto;gap:12px;align-items:center;padding:16px;border:1px solid var(--line);border-radius:var(--r);cursor:pointer;background:var(--bg);color:var(--fg);font:inherit;text-align:left;width:100%}}\n\
.pkg .dot{{width:18px;height:18px;border:1.5px solid var(--fg3);border-radius:50%}}.pkg[aria-checked=true] .dot{{border:5px solid var(--ac)}}\n\
.pkg b{{display:block;font-size:16px}}.pkg small{{display:block;color:var(--fg2);font-size:13px;line-height:1.4}}.pkg .amt{{font-weight:700;text-align:right}}.pkg .amt small{{font-weight:500}}\n\
.badge{{display:inline-block;margin-left:6px;padding:1px 6px;font-size:11px;font-weight:700;letter-spacing:.04em;text-transform:uppercase;background:var(--ac);color:var(--bt);border-radius:calc(var(--r)/2)}}\n\
.code{{display:flex;gap:8px;margin-bottom:4px}}.code input{{margin:0}}.code button{{flex:none;padding:0 16px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg);color:var(--fg);font:inherit;font-weight:600;cursor:pointer}}\n\
details{{margin-bottom:12px}}summary{{cursor:pointer;color:var(--fg2);font-size:14px;padding:4px 0 10px}}\n\
.fine{{color:var(--fg3);font-size:12px;line-height:1.5;text-align:center;margin:12px 0 0}}\n\
.note{{border:1px solid var(--line);border-radius:var(--r);padding:12px 14px;font-size:14px;color:var(--fg2);margin-bottom:20px}}\n\
.stores{{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-top:10px}}.stores .cta{{margin:0;font-size:14px;padding:13px}}\n\
.link{{word-break:break-all;font:12px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--fg2);margin:16px 0 0}}\n\
footer{{max-width:480px;margin:0 auto;padding:0 20px 24px;color:var(--fg3);font-size:12px;display:flex;gap:14px;flex-wrap:wrap;justify-content:center}}footer a{{color:var(--fg3)}}\n\
.spin{{width:28px;height:28px;border:3px solid var(--line);border-top-color:var(--ac);border-radius:50%;animation:s 1s linear infinite;margin:8px 0 20px}}@keyframes s{{to{{transform:rotate(360deg)}}}}\n\
@media (prefers-reduced-motion:reduce){{*{{transition:none!important;animation:none!important}}}}",
        mix(fg, bg, 0.35),
        mix(fg, bg, 0.5),
        mix(fg, bg, 0.85),
        mix(ac, bg, 0.92),
    )
}

fn text_of<'a>(step: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    step.get(key).and_then(Value::as_str)
}

fn step_html(step: &Map<String, Value>, index: usize, input: &RenderInput) -> String {
    let step_type = text_of(step, "type").unwrap_or("");
    let id = text_of(step, "id").unwrap_or("");
    let title = text_of(step, "title").unwrap_or("");
    let subtitle = text_of(step, "subtitle")
        .map(|subtitle| format!("<p class=\"sub\">{}</p>", esc(subtitle)))
        .unwrap_or_default();
    let head = format!("<h1>{}</h1>{subtitle}", esc(title));
    let attrs = format!(
        "data-step=\"{}\" data-type=\"{step_type}\" data-i=\"{index}\" aria-label=\"{}\"",
        esc(id),
        esc(title)
    );
    match step_type {
        "question" => {
            let multiple = step
                .get("multiple")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let role = if multiple {
                String::new()
            } else {
                " role=\"radiogroup\"".to_owned()
            };
            let mut options = String::new();
            for option in step
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let option_id = option.get("id").and_then(Value::as_str).unwrap_or("");
                let next = option.get("next").and_then(Value::as_str).unwrap_or("");
                let label = option.get("label").and_then(Value::as_str).unwrap_or("");
                let state = if multiple {
                    " aria-pressed=\"false\""
                } else {
                    " role=\"radio\" aria-checked=\"false\""
                };
                options.push_str(&format!(
                    "<button type=\"button\" class=\"opt\" data-opt=\"{}\" data-next=\"{}\"{state}>{}</button>",
                    esc(option_id),
                    esc(next),
                    esc(label)
                ));
            }
            let cta = if multiple {
                format!(
                    "<button type=\"button\" class=\"cta\" data-continue disabled>{}</button>",
                    esc(text_of(step, "button_label").unwrap_or("Continue"))
                )
            } else {
                String::new()
            };
            format!(
                "<section {attrs}>{head}<div class=\"opts\"{role} aria-label=\"{}\">{options}</div>{cta}</section>",
                esc(title)
            )
        }
        "info" => {
            let image = https_or_null(step.get("image_url")).map_or_else(String::new, |url| {
                format!("<img class=\"img\" src=\"{}\" alt=\"\">", esc(&url))
            });
            let body = text_of(step, "body")
                .map(|body| format!("<p class=\"body\">{}</p>", esc(body)))
                .unwrap_or_default();
            format!(
                "<section {attrs}>{image}{head}{body}<button type=\"button\" class=\"cta\" data-continue>{}</button></section>",
                esc(text_of(step, "button_label").unwrap_or("Continue"))
            )
        }
        "email" => {
            let value = input
                .context
                .as_ref()
                .and_then(|context| context.email.as_deref())
                .map(|email| format!(" value=\"{}\"", esc(email)))
                .unwrap_or_default();
            let required = if step.get("required").and_then(Value::as_bool) != Some(false) {
                " required"
            } else {
                ""
            };
            format!(
                "<section {attrs}>{head}<label class=\"sr\" for=\"email-{}\">Email</label><input class=\"in\" id=\"email-{}\" type=\"email\" autocomplete=\"email\" inputmode=\"email\" placeholder=\"{}\"{value} data-email{required}><p class=\"err\" data-err role=\"alert\"></p><button type=\"button\" class=\"cta\" data-continue>{}</button></section>",
                esc(id),
                esc(id),
                esc(text_of(step, "placeholder").unwrap_or("you@example.com")),
                esc(text_of(step, "button_label").unwrap_or("Continue"))
            )
        }
        "paywall" => {
            let offering = text_of(step, "offering").unwrap_or("");
            let packages = input.packages.get(offering);
            let empty: Vec<PagePackage> = Vec::new();
            let packages = packages.unwrap_or(&empty);
            let first = step
                .get("highlight_package")
                .and_then(Value::as_str)
                .and_then(|highlight| packages.iter().find(|package| package.id == highlight))
                .or_else(|| packages.first())
                .map(|package| package.id.as_str());
            let features = step
                .get("features")
                .and_then(Value::as_array)
                .filter(|features| !features.is_empty())
                .map(|features| {
                    let items: String = features
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|feature| format!("<li>{}</li>", esc(feature)))
                        .collect();
                    format!("<ul class=\"feat\">{items}</ul>")
                })
                .unwrap_or_default();
            let cards = if packages.is_empty() {
                "<p class=\"note\">No web products in this offering yet. Add a web product to the offering to sell it here.</p>".to_owned()
            } else {
                let mut items = String::new();
                for package in packages {
                    let badge = package.badge.as_deref().map_or_else(String::new, |badge| {
                        format!("<span class=\"badge\">{}</span>", esc(badge))
                    });
                    items.push_str(&format!(
                        "<button type=\"button\" class=\"pkg\" role=\"radio\" data-pkg=\"{}\" aria-checked=\"{}\"><span class=\"dot\"></span><span><b>{}{badge}</b><small>{}</small></span><span class=\"amt\">{}<small>{}</small></span></button>",
                        esc(&package.id),
                        first == Some(package.id.as_str()),
                        esc(&package.name),
                        esc(&package.detail),
                        esc(&package.price),
                        esc(&package.period)
                    ));
                }
                format!(
                    "<div class=\"pkgs\" role=\"radiogroup\" aria-label=\"Plans\">{items}</div>"
                )
            };
            let allow_codes = step
                .get("allow_codes")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let code = if allow_codes {
                let initial = input
                    .context
                    .as_ref()
                    .and_then(|context| context.code.as_deref());
                let value = initial
                    .map(|code| format!(" value=\"{}\"", esc(code)))
                    .unwrap_or_default();
                format!(
                    "<details{}><summary>Have a discount code?</summary><div class=\"code\"><input class=\"in\" data-code autocomplete=\"off\" aria-label=\"Discount code\" placeholder=\"CODE\"{value}><button type=\"button\" data-apply>Apply</button></div><p class=\"ok\" data-code-msg role=\"status\"></p></details>",
                    if initial.is_some() { " open" } else { "" }
                )
            } else {
                String::new()
            };
            let canceled = if input
                .context
                .as_ref()
                .is_some_and(|context| context.canceled)
            {
                "<p class=\"note\">Checkout was cancelled. Pick a plan to try again.</p>"
            } else {
                ""
            };
            let terms = if input.look.terms_url.is_some() || input.look.privacy_url.is_some() {
                " By continuing you accept the terms below."
            } else {
                ""
            };
            format!(
                "<section {attrs}>{canceled}{head}{features}{cards}{code}<p class=\"err\" data-err role=\"alert\"></p><button type=\"button\" class=\"cta\" data-checkout{}>{}</button><p class=\"fine\">Payments are processed securely by Stripe.{terms}</p></section>",
                if packages.is_empty() { " disabled" } else { "" },
                esc(text_of(step, "button_label").unwrap_or("Continue"))
            )
        }
        "success" => {
            let ok = input.success.as_ref();
            let actions = match ok {
                Some(ok) if input.live => {
                    if ok.status == "processing" {
                        "<div class=\"spin\" aria-hidden=\"true\"></div><p class=\"note\" role=\"status\">Your payment is processing. This page updates by itself.</p>".to_owned()
                    } else if ok.status == "identified" {
                        "<p class=\"note\">Your purchase is linked to your account. Open the app to use it.</p>".to_owned()
                    } else if let Some(redeem_url) = &ok.redeem_url {
                        format!(
                            "<a class=\"cta\" href=\"{}\" data-redeem>Open the app</a>",
                            esc(redeem_url)
                        )
                    } else {
                        String::new()
                    }
                }
                _ => "<a class=\"cta\" href=\"#\" data-noop>Open the app</a>".to_owned(),
            };
            let stores = match ok {
                Some(ok) if ok.status != "processing" => {
                    let app_store = https_or_null_str(ok.app_store_url.as_deref());
                    let play_store = https_or_null_str(ok.play_store_url.as_deref());
                    if app_store.is_some() || play_store.is_some() {
                        format!(
                            "<p class=\"fine left\">No app yet? Install it, then come back and tap Open the app.</p><div class=\"stores\">{}{}</div>",
                            app_store.map_or_else(String::new, |url| format!(
                                "<a class=\"cta ghost\" href=\"{}\">App Store</a>",
                                esc(&url)
                            )),
                            play_store.map_or_else(String::new, |url| format!(
                                "<a class=\"cta ghost\" href=\"{}\">Google Play</a>",
                                esc(&url)
                            ))
                        )
                    } else {
                        String::new()
                    }
                }
                _ => String::new(),
            };
            let link = match ok {
                Some(ok)
                    if ok.status == "paid"
                        && ok.redeem_url.is_some()
                        && step.get("show_redemption").and_then(Value::as_bool) != Some(false) =>
                {
                    format!(
                        "<p class=\"link\">Or open this link on your phone: {}</p>",
                        esc(ok.redeem_url.as_deref().unwrap_or(""))
                    )
                }
                _ => String::new(),
            };
            let body = text_of(step, "body")
                .map(|body| format!("<p class=\"body\">{}</p>", esc(body)))
                .unwrap_or_default();
            format!("<section {attrs}>{head}{body}{actions}{stores}{link}</section>")
        }
        _ => String::new(),
    }
}

fn https_or_null_str(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| {
            text.starts_with("https://")
                && !text
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
        })
        .map(str::to_owned)
}

/// The page's script, verbatim from `render.ts`.
const SCRIPT: &str = r##"(function(){
var D=JSON.parse(document.getElementById("fr-data").textContent);var steps=[].slice.call(document.querySelectorAll("section[data-step]"));
var cur=0,hist=[],answers={},email=D.ctx.email||"",sent={};
function idx(id){for(var i=0;i<steps.length;i++)if(steps[i].getAttribute("data-step")===id)return i;return -1}
function send(type,extra){if(D.mode!=="live"||!D.urls.events)return;var b=JSON.stringify(Object.assign({type:type,funnel_id:D.ctx.funnel_id,link_id:D.ctx.link_id,session_id:D.ctx.session_id,app_user_id:D.ctx.app_user_id||D.ctx.visitor_id,query:D.ctx.query,page_url:location.origin+location.pathname},extra||{}));
try{if(navigator.sendBeacon&&navigator.sendBeacon(D.urls.events,new Blob([b],{type:"application/json"})))return}catch(e){}try{fetch(D.urls.events,{method:"POST",headers:{"content-type":"application/json"},body:b,keepalive:true})}catch(e){}}
function stepInfo(i){var s=steps[i];return{step_id:s.getAttribute("data-step"),step_type:s.getAttribute("data-type"),step_index:i}}
function show(i,push){if(i<0||i>=steps.length)return;if(push)hist.push(cur);steps[cur].classList.remove("on");cur=i;steps[i].classList.add("on");
var payable=steps.filter(function(s){return s.getAttribute("data-type")!=="success"}).length||1;var bar=document.querySelector(".bar i");if(bar)bar.style.width=Math.min(100,Math.round((i+1)/payable*100))+"%";
var back=document.querySelector(".back");if(back)back.style.visibility=hist.length&&steps[i].getAttribute("data-type")!=="success"?"visible":"hidden";
var k="v"+i;if(!sent[k]){sent[k]=1;send("step_viewed",stepInfo(i))}var f=steps[i].querySelector("input,button");if(f&&D.focus)try{f.focus({preventScroll:true})}catch(e){}D.focus=true;window.scrollTo(0,0)}
function next(from,target){var info=stepInfo(from);send("step_completed",Object.assign(info,{answer:answers[info.step_id]===undefined?null:answers[info.step_id]}));var t=target?idx(target):-1;show(t>=0?t:from+1,true)}
steps.forEach(function(s,i){var type=s.getAttribute("data-type"),id=s.getAttribute("data-step");
if(type==="question"){var multi=!!s.querySelector("[aria-pressed]");var opts=[].slice.call(s.querySelectorAll(".opt"));var c=s.querySelector("[data-continue]");
opts.forEach(function(o){o.addEventListener("click",function(){if(multi){o.setAttribute("aria-pressed",o.getAttribute("aria-pressed")==="true"?"false":"true");var sel=opts.filter(function(x){return x.getAttribute("aria-pressed")==="true"});answers[id]=sel.map(function(x){return x.textContent});if(c)c.disabled=!sel.length}
else{opts.forEach(function(x){x.setAttribute("aria-checked",x===o?"true":"false")});answers[id]=o.textContent;setTimeout(function(){next(i,o.getAttribute("data-next"))},180)}})});
if(c)c.addEventListener("click",function(){next(i,null)})}
else if(type==="email"){var inp=s.querySelector("[data-email]"),er=s.querySelector("[data-err]");s.querySelector("[data-continue]").addEventListener("click",function(){var v=inp.value.trim();
if((inp.required||v)&&!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(v)){er.textContent="Enter a valid email address.";inp.focus();return}er.textContent="";email=v;answers[id]=v?"provided":"skipped";next(i,null)})}
else if(type==="paywall"){var pk=[].slice.call(s.querySelectorAll(".pkg"));pk.forEach(function(p){p.addEventListener("click",function(){pk.forEach(function(x){x.setAttribute("aria-checked",x===p?"true":"false")})})});
var code=s.querySelector("[data-code]"),msg=s.querySelector("[data-code-msg]"),er2=s.querySelector("[data-err]"),applied=null;
function sel(){var x=s.querySelector('.pkg[aria-checked="true"]');return x?x.getAttribute("data-pkg"):null}
var ap=s.querySelector("[data-apply]");if(ap)ap.addEventListener("click",function(){var v=code.value.trim();if(!v){msg.textContent="";applied=null;return}
if(D.mode!=="live"){msg.className="ok";msg.textContent="Codes are checked on the live page.";return}
fetch(D.urls.discount,{method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify({project:D.ctx.project,slug:D.ctx.slug,package:sel(),code:v,app_user_id:D.ctx.app_user_id})}).then(function(r){return r.json()}).then(function(j){
if(j.valid){applied=v;msg.className="ok";msg.textContent=j.message}else{applied=null;msg.className="err";msg.textContent=j.message||"This code is not valid."}}).catch(function(){msg.className="err";msg.textContent="Could not check the code. Try again."})});
var btn=s.querySelector("[data-checkout]");btn.addEventListener("click",function(){var p=sel();if(!p){er2.textContent="Pick a plan.";return}answers[id]=p;
if(D.mode!=="live"){var si=steps.length-1;send("step_completed",stepInfo(i));show(si,true);return}
btn.disabled=true;er2.textContent="";send("step_completed",Object.assign(stepInfo(i),{answer:p}));
var v=code&&code.value.trim()?code.value.trim():null;
fetch(D.urls.checkout,{method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify({project:D.ctx.project,slug:D.ctx.slug,package:p,code:v,email:email||null,app_user_id:D.ctx.app_user_id,visitor_id:D.ctx.visitor_id,session:D.ctx.session_id,answers:answers,query:D.ctx.query})})
.then(function(r){return r.json().then(function(j){return{ok:r.ok,j:j}})}).then(function(x){if(x.ok&&x.j.url){location.href=x.j.url}else{btn.disabled=false;er2.textContent=x.j.message||"Checkout could not start. Try again."}})
.catch(function(){btn.disabled=false;er2.textContent="Checkout could not start. Check your connection and try again."})})}
else{var cc=s.querySelector("[data-continue]");if(cc)cc.addEventListener("click",function(){next(i,null)})}
var n=s.querySelector("[data-noop]");if(n)n.addEventListener("click",function(e){e.preventDefault()})});
var b=document.querySelector(".back");if(b)b.addEventListener("click",function(){if(hist.length){var p=hist.pop();steps[cur].classList.remove("on");cur=p;steps[p].classList.add("on");show(p,false)}});
window.addEventListener("message",function(e){if(D.mode==="preview"&&e.data&&e.data.rdStep){var t=idx(e.data.rdStep);if(t>=0){hist=[];show(t,false)}}});
var start=D.start?idx(D.start):0;D.focus=false;if(D.mode==="live"&&!D.success)send("funnel_viewed",{});show(start<0?0:start,false);
if(D.success&&D.success.status==="processing")setTimeout(function(){location.reload()},2500);
var rd=document.querySelector("[data-redeem]");if(rd&&D.success&&D.success.deep_link&&/iPhone|iPad|Android/.test(navigator.userAgent)){rd.addEventListener("click",function(e){e.preventDefault();location.href=D.success.deep_link;setTimeout(function(){location.href=rd.href},1500)})}
})();"##;

/// `renderFunnelPage`.
pub(crate) fn render_funnel_page(input: &RenderInput) -> String {
    let nonce = input
        .nonce
        .as_deref()
        .map(|nonce| format!(" nonce=\"{}\"", esc(nonce)))
        .unwrap_or_default();
    let steps = input
        .funnel
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let body: String = steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| step.as_object().map(|step| step_html(step, index, input)))
        .collect();
    let logo = https_or_null_str(input.look.logo_url.as_deref());
    let brand = match logo {
        Some(logo) => format!(
            "<div class=\"brand\"><img src=\"{}\" alt=\"{}\"></div>",
            esc(&logo),
            esc(&input.look.app_name)
        ),
        None => format!("<div class=\"brand\">{}</div>", esc(&input.look.app_name)),
    };
    let mut legal = Vec::new();
    if let Some(url) = https_or_null_str(input.look.terms_url.as_deref()) {
        legal.push(format!("<a href=\"{}\">Terms</a>", esc(&url)));
    }
    if let Some(url) = https_or_null_str(input.look.privacy_url.as_deref()) {
        legal.push(format!("<a href=\"{}\">Privacy</a>", esc(&url)));
    }
    if let Some(email) = &input.look.support_email
        && let Some((local, domain)) = email.split_once('@')
        && !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !email
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '<' | '>' | '"'))
    {
        legal.push(format!("<a href=\"mailto:{}\">Support</a>", esc(email)));
    }
    let footer = if legal.is_empty() {
        String::new()
    } else {
        format!("<footer>{}</footer>", legal.join(""))
    };
    let context = input.context.clone().unwrap_or_default();
    let urls = input.urls.clone().unwrap_or_default();
    let mut ctx = Map::new();
    ctx.insert("project".to_owned(), opt_json(context.project.as_deref()));
    ctx.insert("slug".to_owned(), opt_json(context.slug.as_deref()));
    ctx.insert(
        "funnel_id".to_owned(),
        opt_json(context.funnel_id.as_deref()),
    );
    ctx.insert("link_id".to_owned(), opt_json(context.link_id.as_deref()));
    ctx.insert(
        "session_id".to_owned(),
        opt_json(context.session_id.as_deref()),
    );
    ctx.insert(
        "app_user_id".to_owned(),
        opt_json(context.app_user_id.as_deref()),
    );
    ctx.insert(
        "visitor_id".to_owned(),
        opt_json(context.visitor_id.as_deref()),
    );
    ctx.insert("email".to_owned(), opt_json(context.email.as_deref()));
    ctx.insert("query".to_owned(), json!(context.query));
    let mut data = Map::new();
    data.insert(
        "mode".to_owned(),
        json!(if input.live { "live" } else { "preview" }),
    );
    data.insert("start".to_owned(), opt_json(input.start_step_id.as_deref()));
    data.insert(
        "urls".to_owned(),
        json!({
            "checkout": urls.checkout,
            "events": urls.events,
            "discount": urls.discount,
        }),
    );
    data.insert(
        "success".to_owned(),
        match &input.success {
            Some(success) => json!({
                "status": success.status,
                "redeem_url": success.redeem_url,
                "deep_link": success.deep_link,
                "app_store_url": success.app_store_url,
                "play_store_url": success.play_store_url,
            }),
            None => Value::Null,
        },
    );
    data.insert("ctx".to_owned(), Value::Object(ctx));
    let title = input
        .title
        .clone()
        .unwrap_or_else(|| input.look.app_name.clone());
    let notice = input
        .notice
        .as_deref()
        .map(|notice| format!("<p class=\"note\" role=\"status\">{}</p>", esc(notice)))
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{}</title><style{nonce}>{}</style></head><body><main class=\"wrap\"><div class=\"top\">{brand}<button type=\"button\" class=\"back\">Back</button></div><div class=\"bar\" aria-hidden=\"true\"><i></i></div>{notice}{body}</main>{footer}<script type=\"application/json\" id=\"fr-data\">{}</script><script{nonce}>{SCRIPT}</script></body></html>",
        esc(&title),
        css(&theme_of(input.funnel.get("theme"))),
        script_json(&Value::Object(data)),
    )
}

fn opt_json(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |value| json!(value))
}

/// `renderMessagePage`.
pub(crate) fn render_message_page(
    title: &str,
    body: &str,
    look: Option<&PageLook>,
    theme: Option<&Value>,
    nonce: Option<&str>,
    action: Option<(&str, &str)>,
) -> String {
    let nonce = nonce
        .map(|nonce| format!(" nonce=\"{}\"", esc(nonce)))
        .unwrap_or_default();
    let action = action
        .map(|(label, href)| {
            format!(
                "<a class=\"cta gap\" href=\"{}\">{}</a>",
                esc(href),
                esc(label)
            )
        })
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{}</title><style{nonce}>{}</style></head><body><main class=\"wrap\"><div class=\"top\"><div class=\"brand\">{}</div></div><section class=\"on msg\"><h1>{}</h1><p class=\"body\">{}</p>{action}</section></main></body></html>",
        esc(title),
        css(&theme_of(theme)),
        esc(look.map(|look| look.app_name.as_str()).unwrap_or("")),
        esc(title),
        esc(body),
    )
}

/// `purchaseLinkFunnel`: the two-step funnel a purchase link shows.
pub(crate) fn purchase_link_funnel(title: &str, offering: &str, allow_codes: bool) -> Value {
    json!({
        "theme": crate::web::default_theme_value(),
        "steps": [
            {"id": "paywall", "type": "paywall", "title": title, "offering": offering, "allow_codes": allow_codes, "button_label": "Continue to payment"},
            {"id": "success", "type": "success", "title": "Thank you for your purchase", "body": "Open the app to start using it. Your purchase is waiting there.", "show_redemption": true}
        ]
    })
}

/// `priceLabels` from a web product.
pub(crate) fn price_labels(
    amount_minor: i64,
    currency: &str,
    interval: Option<&str>,
    interval_count: Option<i32>,
    trial_days: Option<i32>,
) -> (String, String, String) {
    let price = crate::discounts::format_money(amount_minor, currency);
    let period = period_label(interval, interval_count);
    let detail = match (trial_days.filter(|days| *days > 0), interval) {
        (Some(days), Some(_)) => format!("{days}-day free trial, then {price} {period}"),
        (None, Some(_)) => format!("{price} {period}, cancel anytime"),
        (_, None) => format!("{price} one-time payment"),
    };
    (price, period, detail)
}

/// `periodLabel`.
fn period_label(interval: Option<&str>, count: Option<i32>) -> String {
    let Some(interval) = interval else {
        return "once".to_owned();
    };
    let n = count.unwrap_or(1);
    if interval == "month" && n == 3 {
        return "every 3 months".to_owned();
    }
    if interval == "month" && n == 6 {
        return "every 6 months".to_owned();
    }
    if n == 1 {
        return format!("per {interval}");
    }
    format!("every {n} {interval}s")
}

/// `lookOf`.
pub(crate) fn look_of(config: &Map<String, Value>) -> PageLook {
    let text = |key: &str| config.get(key).and_then(Value::as_str).map(str::to_owned);
    PageLook {
        app_name: text("app_name").unwrap_or_default(),
        logo_url: text("logo_url"),
        terms_url: text("terms_url"),
        privacy_url: text("privacy_url"),
        support_email: text("support_email"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_matches_the_typescript() {
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }

    #[test]
    fn price_labels_match_the_typescript() {
        assert_eq!(
            price_labels(999, "USD", Some("month"), Some(1), Some(7)),
            (
                "$9.99".to_owned(),
                "per month".to_owned(),
                "7-day free trial, then $9.99 per month".to_owned()
            )
        );
        assert_eq!(
            price_labels(9900, "USD", None, None, None),
            (
                "$99.00".to_owned(),
                "once".to_owned(),
                "$99.00 one-time payment".to_owned()
            )
        );
    }
}
