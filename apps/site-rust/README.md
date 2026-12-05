# FullRevenue site, Rust (Zola)

A standalone Zola port of the marketing site. The ported slice is the home page, `/pricing`,
`/compare` and all 10 `/compare/<slug>` detail pages, `/features` and all 19
`/features/<slug>` detail pages, `/integrations` and all 38 `/integrations/<slug>` detail pages,
`/migrate-from-revenuecat`, `/open-source-revenuecat`, the four vendor alternatives and the
cheaper-alternatives guide, `/self-host`, the two RevenueCat alternative overview pages, and all
9 `/sdks/<slug>`, 5 `/stores/<slug>` and 8 `/solutions/<slug>` pages, the `/sdks`, `/stores` and
`/solutions` hubs, the Adapty and Superwall pricing pages, the standalone pages, the six legal
pages, the three free-tool calculators, all 43 `/charts/<slug>` and 45 `/glossary/<slug>` pages,
the `/charts`, `/glossary`, `/tools` and `/watch` hubs, the 42 `/errors/<slug>` pages, the six
`/watch/<slug>` video pages, the `/errors`, `/docs`, `/blog` and `/changelog` entry points, and the
the docs hub, the two getting-started plus six concepts docs pages, the remaining 203
API/errors/guides/help/migrate/notifications/SDK/webhook docs pages, the 10 docs section indexes
and all 63 blog posts. The docs and blog pages render natively from the Markdown in
`fullappio/fullrevenue`; every other page is ported from its Astro page, templates and components. It is the reference for the rest of
`prd/rust-migration/PRD.md` §AD-4 (B10). `apps/site` stays the production site until the cutover.

## Requirements

- Zola 0.23.6 (tested with the official `zola-v0.23.6-x86_64-unknown-linux-gnu` binary;
  `cargo install zola --locked` also works).
- Nothing else: the app does not run Node at build or serve time.

## Build and serve

```bash
cd apps/site-rust
zola build                 # writes public/
zola serve --port 5202     # http://localhost:5202, live reload
```

`config.toml` sets `base_url = "http://localhost:5202"`, `compile_sass = false`,
`build_search_index = false` and `output_dir = "public"`. Canonical, Open Graph and JSON-LD URLs
use `extra.site_url` (`https://up.vocostar.com`) so local output carries production metadata.

## Layout

```
config.toml
content/_index.md                          home front matter
content/pricing/_index.md                  /pricing
content/compare/_index.md                  /compare hub
content/compare/<slug>/_index.md           the 10 comparison detail pages
content/features/_index.md                 /features hub
content/features/<slug>/_index.md          the 19 feature detail pages
content/integrations/_index.md             /integrations hub
content/integrations/<slug>/_index.md      the 38 integration detail pages
content/migrate-from-revenuecat/_index.md  /migrate-from-revenuecat
content/open-source-revenuecat/_index.md   /open-source-revenuecat
content/<slug>/_index.md                   the alternative/vendor pages and /self-host
content/{sdks,stores,solutions}/_index.md  the three section hubs
content/{sdks,stores,solutions}/<slug>/_index.md  the 9 SDK, 5 store and 8 solution pages
content/pricing/{adapty,superwall}/_index.md      the two vendor pricing pages
content/<slug>/_index.md                   the standalone pages
content/legal/<slug>/_index.md             terms, privacy, DPA, licensing, acceptable use, cookies
content/tools/<slug>/_index.md             the three free-tool calculators
content/charts/_index.md                   the /charts hub
content/charts/<slug>/_index.md            the 43 chart pages
content/glossary/_index.md                 the /glossary hub
content/glossary/<slug>/_index.md          the 45 glossary pages
content/tools/_index.md                    the /tools hub
content/errors/<slug>/_index.md            the 42 SDK error pages
content/watch/<slug>/_index.md             the six video pages
content/errors/_index.md                   the /errors hub
content/docs/_index.md                     the /docs hub (native frame, authored section list)
content/docs/**/_index.md                  the 211 docs and API pages and the 10 section
                                           indexes, each with its Markdown body from the docs repo
content/blog/**/_index.md                  the 63 blog posts with their Markdown bodies
                                           (regenerate with scripts/import-docs.mjs)
content/changelog/_index.md                /changelog
data/home.json                             cards, code samples, pricing rows, FAQ, integration logos
data/pricing.json                          plans, billing steps, calculator rows, plan table, clips, evidence
data/compare.json                          the comparison card groups
data/compare_pages.json                    every comparison detail page (head, sections, CTA,
                                           meta, JSON-LD), keyed by slug
data/features.json                         the features hub + every detail page (head, sections, meta, JSON-LD)
data/integrations.json                     the six integration groups, cards, clip and FAQ
data/integrations_pages.json               every integration detail page (head, sections, CTA,
                                           meta, JSON-LD), keyed by slug
data/migrate.json                          the migrate page head, steps, four sections and FAQ
data/open-source.json                      the vendor page head, five body sections, FAQ and related cards
data/alt_pages.json                        the 4 vendor alternatives, the 2 RevenueCat overview
                                           pages, the cheaper-alternatives guide and /self-host
data/landing_pages.json                    the 9 SDK, 5 store and 8 solution landing pages, keyed
                                           by section and slug
data/hubs.json                             the /sdks, /stores and /solutions hubs
data/vendor_pricing_pages.json             the Adapty and Superwall pricing pages
data/misc_pages.json                       standalone, legal and tool pages (main HTML, meta, JSON-LD,
                                           page scripts)
data/charts_pages.json                     the 43 chart pages (main HTML, meta, JSON-LD)
data/glossary_pages.json                   the 45 glossary pages (main HTML, meta, JSON-LD)
data/hub_main_pages.json                   the chart, glossary and tools hubs
data/error_pages.json                      the 42 SDK error pages
data/watch_pages.json                      the six video pages
data/content_pages.json                    the errors, docs, blog and changelog entry points
                                           (the /docs hub now uses JSON-LD only)
data/doc_pages.json                        JSON-LD for the concepts/getting-started pages; the
data/docs_<section>.json                   bodies are Markdown in content/docs
data/docs_index_pages.json                 JSON-LD for the docs section indexes
data/blog_pages.json                       JSON-LD for the 63 blog posts
data/docs_nav.json                         docs sidebar sections, items, labels, prev/next and
                                           each page's edit URL and section name
data/blog_meta.json                        blog titles, publication dates and newer/older posts
data/navigation.json                       header, mobile sheet, footer columns and site links
templates/base.html                        document head (meta, OG, JSON-LD block, analytics, CSS) and shell
templates/index.html                       the home page
templates/pricing.html                     pricing, including the calculator and its inline script
templates/compare.html                     the comparison hub
templates/compare-detail.html              one comparison detail page, selected by slug
templates/features.html                    the features Hub
templates/feature.html                     one feature detail page, selected by front-matter slug
templates/integrations.html                the integrations Hub
templates/integration.html                 one integration detail page, selected by slug
templates/migrate.html                     the migration guide
templates/open-source.html                 the open-source vendor page
templates/alt.html                         the alternative/vendor pages and /self-host, by slug
templates/landing.html                     the shared SDK/store/solution landing template
templates/hub-page.html                    the shared SDK/store/solution hub template
templates/vendor-pricing.html              the two vendor pricing pages
templates/standalone.html                  standalone + legal pages
templates/tool.html                        the three calculator pages
templates/chart-page.html                  the chart pages
templates/glossary-page.html               the glossary pages
templates/hub-main.html                    the chart, glossary and tools hubs
templates/error-page.html                  the SDK error pages
templates/watch-page.html                  the video pages
templates/content-hub.html                 the errors, blog and changelog hubs
templates/docs-page.html                   the native Docs layout: sidebar, breadcrumbs, article,
                                           meta, prev/next, Cloud card and TOC
templates/docs-entry.html                  the /docs hub (native frame + content/docs/_index.md)
templates/doc-page.html                    the eight getting-started/concepts pages
templates/doc-<section>.html               the eight remaining docs section templates
templates/blog-post.html                   the blog posts
templates/docs-index.html                  the docs section indexes
templates/partials/docs-frame.html          the Docs frame; docs-sidebar is inline and docs-toc
                                           renders headings 2 and 3 from Zola's page TOC
templates/partials/docs-search.html         the ⌘K search dialog and its Pagefind script
templates/partials/docs-page-script.html    copy buttons, mobile drawer and TOC highlighting
scripts/import-docs.mjs                    docs repo → content/docs/**, content/blog/** and the
                                           two docs data files (see below)
templates/partials/                        header, footer, breadcrumbs (1 and 2 levels), CTAs, logo,
                                           JSON-LD, CSS, scripts
static/                                    compiled images + fonts copied from apps/site/dist
```

## Pixel parity

The gate is `tools/visual-parity` (Playwright + pixelmatch, 0.1% budget). Serve the Astro
baseline and the Zola build side by side:

```bash
# terminal 1 — Astro baseline
cd apps/site/dist && python3 -m http.server 5201

# terminal 2 — Zola
cd apps/site-rust && zola build && cd public && python3 -m http.server 5202

# terminal 3 — every feature detail page at desktop width
cd tools/visual-parity
for s in ads ai-connectors charts customer-center customer-lists experiments funnels \
         integrations migration offline-entitlements paywalls purchase-links refund-control \
         rest-api support trusted-entitlements web-billing webhooks win-back; do
  node run.mjs --a http://localhost:5201 --b http://localhost:5202 \
    --only site-feature-$s --viewports 1440x1000
done

# representative pages at phone width
for s in ads paywalls ai-connectors; do
  node run.mjs --a http://localhost:5201 --b http://localhost:5202 \
    --only site-feature-$s --viewports 390x844
done

# hub regression
node run.mjs --a http://localhost:5201 --b http://localhost:5202 --only site-features

# every integration detail page at desktop width
# (write the 38 site-integration-* entries from routes.json to /tmp/integration-routes.json)
node run.mjs --a http://localhost:5201 --b http://localhost:5202 \
  --routes /tmp/integration-routes.json --viewports 1440x1000

# representative integration pages at phone width
node run.mjs --a http://localhost:5201 --b http://localhost:5202 \
  --routes /tmp/integration-routes-3.json --viewports 390x844

# integrations hub regression
node run.mjs --a http://localhost:5201 --b http://localhost:5202 --only site-integrations
```

Results on 2026-11-30: **0.0000%** for all 19 feature pages at 1440×1000, and for `ads`,
`paywalls` and `ai-connectors` at 390×844. The `site-features` hub is 0.0000% at both widths, as
are the previously ported routes. The navigation marks Features current through `active_nav`.

**Integrations:** **0.0000%** for all 38 `/integrations/<slug>` pages at 1440×1000 (36 partner
integrations plus `webhooks` and `data-exports`), and for `amplitude`, `webhooks` and
`data-exports` at 390×844. The full-page run on `data-exports` is 0.0000% at 1440×1000. The
`site-integrations` hub is 0.0000% at both widths.

**Compare:** **0.0000%** for all 10 `/compare/<slug>` pages at 1440×1000, and for
`fullrevenue-vs-revenuecat` and `revenuecat-vs-superwall-vs-fullrevenue` at 390×844. The full-page
run on `fullrevenue-vs-revenuecat` is 0.0000% at 1440×1000. The `site-compare` hub is 0.0000% at
both widths.

**Alternatives and self-host:** **0.0000%** for all 8 pages at 1440×1000, and for
`revenuecat-alternatives` and `cheaper-revenuecat-alternatives` at 390×844. Full-page
`adapty-alternative` is 0.0000% directly; `revenuecat-alternatives` is 0.0000% with the settled
scroll run (0 / 27,053,280) because its evidence and YouTube thumbnails are lazy. The
`site-compare` and `site-home` regressions are 0.0000%.

**SDKs, stores and solutions:** **0.0000%** for all 22 pages at 1440×1000; at 390×844 `ios`,
`flutter`, `app-store`, `stripe`, `web-to-app` and `ai-built-apps` are 0.0000%. Full-page `ios`
is 0.0000% directly. The `site-home`, `site-features` and `site-integrations` regressions are
0.0000%.

**Hubs and vendor pricing:** **0.0000%** for `/sdks`, `/stores`, `/solutions`, `/pricing/adapty`
and `/pricing/superwall` at 1440×1000; `sdks` and `pricing/adapty` are 0.0000% at 390×844.
Full-page `pricing/superwall` is 0.0000% (0 / 8,784,000) with its calculator settled. The hub
cards intentionally link `/sdks/<slug>/`, `/stores/<slug>/` and `/solutions/<slug>/` so they hit
the Zola pages without a redirect; that href difference is the only DOM difference from Astro.

**Standalone, legal and tools:** **0.0000%** for all 16 pages at 1440×1000; `contact-sales` and
`tools/revenuecat-fee-calculator` are 0.0000% at 390×844. Full-page `contact-sales` is 0.0000%.
Tool calculators and the contact form use the same scripts as Astro; the two externally failing
requests (the Cloudflare Stream iframe on `revenuecat-mcp`, `/api/geo` on the static server) fail
identically on both sides. The `site-home` and `site-pricing` regressions are 0.0000%.

**Charts and glossary:** **0.0000%** for all 43 chart pages and all 45 glossary pages at
1440×1000. At 390×844 `chart/mrr`, `chart/paywall-conversion-rate`,
`chart/cohort-explorer`, `glossary/mrr`, `glossary/web-to-app` and `glossary/win-back-offer` are
0.0000%. Full-page `chart/mrr` is 0.0000%. The `site-home` and `site-features` regressions are
0.0000%. Chart pages use the stored captured screenshots; no chart is JS-rendered on the page.

**Hubs, errors and videos:** **0.0000%** for the `/charts`, `/glossary` and `/tools` hubs and
all 42 `/errors/<slug>` pages and 6 `/watch/<slug>` pages at 1440×1000. At 390×844 three error
pages (`network-error`, `purchase-cancelled-error`, `unknown-error`) and two video pages
(`fullrevenue-first-purchase`, `fullrevenue-platform-demo`) are 0.0000%. Full-page `/charts` is
0.0000%. The chart/glossary/tools hub cards link the ported detail pages with Zola's trailing
slash. The only non-200 is the Cloudflare Stream iframe on the ChatGPT video page, which returns
403 identically on both sides. `site-chart-mrr` and `site-home` regressions are 0.0000%.

**Docs and blog (native Markdown):** **0.0000% for all 286 docs and blog routes at both
1440×1000 and 390×844** — the `/docs` hub, the 10 section indexes, all 212 docs and API pages
and all 63 blog posts (286 × 2 viewports, 0 failures; the earlier sweep had 286/286 at 1440).
Full-page runs on `docs/guides/going-to-production` and `subscription-app-metrics` are 0.0000%.
The docs sidebar, TOC, meta/prev/next and copy buttons come from the native frame; only the
Code-fence syntax highlighting and GFM tables are pre-rendered by `scripts/import-docs.mjs` as
described above. The 12 previously failing routes — the long
`google-subscription-pause-schedule-changed` H1, the iOS/web/Capacitor/Cordova/KMP/React
Native/Unity SDK pages and the four webhook pages with literal backticks — are all 0.0000%.
`site-home`, `site-pricing`, `site-features` and the other ported page regressions are 0.0000%.

**Docs and blog are native Markdown.** `content/docs/**` and `content/blog/**` hold the page
bodies copied from `fullappio/fullrevenue`; Zola renders headings, anchors, lists, blockquotes, inline
code, images and the on-page TOC, and `templates/partials/docs-frame.html` supplies the Docs
sidebar, breadcrumbs, meta line, prev/next, Cloud card and search dialog. `scripts/import-docs.mjs`
prepares the bodies at import time:
- fenced code is pre-highlighted with the same Shiki theme and `.codeblock` markup as Astro
  (CSS-variable colours, so light and dark both work), with the language label and copy button;
- every heading gets the github-slugger id Astro uses, and the `#` anchor is placed inside the
  heading with no preceding space;
- relative links and images are rewritten to site URLs, bare URLs and emails get GFM autolinks,
  long H1 tokens get Astro's `<wbr>` break points, and a linked video poster becomes the
  Cloudflare Stream player;
- GFM tables are rendered by the same Markdown parser Astro uses (`satteri`) and wrapped in the
  `.table-wrap` scroll container;
- code blocks immediately followed by text (or by another fence) are kept inside the raw HTML
  block, so the following Markdown is not swallowed and tight list items stay tight.
Run it when the docs repo changes, then `zola build && pagefind --site public` (or
`scripts/rust/build-site.sh`). The docs/blog data JSON files now only carry JSON-LD.

Full-page screenshots of a page with a clip poster are racy in the shared harness: the poster is
`loading="lazy"`, so Chromium sometimes captures one side before the poster decode. A settled run
that walks the page to fire every `IntersectionObserver`, waits for `document.images`, then
screenshots, compares paywalls at **0.0000%** (0 / 14,571,360 pixels for 1440×1000; 0 / 5,037,630
for 390×844). No CSS or page state needed masking.

The harness route entries use its per-side paths because the two builds disagree on URL shape:

```json
{ "name":"site-feature-paywalls", "pathA":"/features/paywalls.html", "pathB":"/features/paywalls/", "public":true, "waitFor":"body" }
```

Same for the other 18 feature slugs and the 38 integration slugs, plus the previously added site
routes for home, pricing, compare, features, integrations, migrate and open-source.

## How the port works

- **CSS is not rewritten.** The two inline `<style>` blocks (the `@font-face` block and the
  compiled design-system/component CSS) are copied verbatim into `templates/base.html` from the
  Astro output. Astro scopes component styles with `data-astro-cid-*` selectors, so the templates
  keep those attributes on the elements the selectors target. Each page's own scoped CSS is its
  `page_css` block, appended inside the same `<style>` after the shared CSS, as in the Astro build.
  Feature detail pages add the shared Blocks, Related, Evidence, Visual and Landing styles.
- **Assets are copied verbatim** into `static/`: 3 WOFF2 fonts, every image variant the ported
  pages use, the clips, the evidence crops and full pages, every partner logo, `adjust.png`, the
  favicons, `site.webmanifest`, `llms.txt`, 295 OG cards, every docs/blog Markdown twin, the
  OpenAPI document, the blog covers and every diagram the posts reference. Only files the ported
  pages reference are present (2213 files, 94 MB), not all 141 MB of `apps/site/dist/_astro`.
- **Content lives in data files, except docs and blog.** `data/features.json` has a `hub` object
  and a `pages` map keyed by slug; each page carries its title, description, head block (headline,
  screenshot, buttons), its rendered body sections, meta and JSON-LD. The other data files hold
  the remaining pages' repeated content. Inline HTML (`<code>`, `<strong>`, tables, rendered
  component bodies) is preserved as rendered; the templates supply the frame (breadcrumbs, CTA).
  Docs and blog are the exception: their bodies are Markdown in `content/`, and their data files
  keep only the per-page JSON-LD.
- **Header/footer/nav are real partials** driven by `data/navigation.json`. A page marks its nav
  item with `active_nav`; `/pricing`, `/features`, every `/features/<slug>` and
  `/migrate-from-revenuecat` set it, which reproduces the Astro `aria-current="page"` marker in
  the desktop nav and the mobile sheet.
- **The pricing calculator is the Astro script**, copied verbatim; the initial values are rendered
  into the HTML so the page is correct before the script runs.

## Build outputs and URL policy

- **Sitemap:** `generate_sitemap = true`. Zola's `public/sitemap.xml` has **552 URLs**, the same
  set as Astro's `sitemap.xml` after normalizing hosts and the trailing slash: 0 missing, 0 extra.
  Zola writes `http://localhost:5202/<path>/` from `base_url`; a production build should pass
  `zola build --base-url https://up.vocostar.com`. Zola omits Astro's `lastmod`/`priority` values and
  the six video sitemap entries; URL coverage is identical.
- **robots.txt** and **_headers**: copied byte-for-byte from `apps/site/dist` and compared equal.
- **404:** `templates/404.html` is the exact Astro 404 document. `site-404` compares
  `/404.html` on both servers at 1440×1000: **0.0000%**.
- **_redirects:** Astro's 30 redirect rules are kept first, followed by **551 generated 301
  rules** mapping every content URL from its Astro `.html` form to the Zola directory URL
  (`/pricing.html` → `/pricing/`, `/features/ads.html` → `/features/ads/`, and so on). The file
  is `static/_redirects` and is deployed with the site.
- **URL policy:** Zola directory URLs with a trailing slash are canonical for serving; canonical
  and Open Graph tags keep the production form without a trailing slash
  (`https://up.vocostar.com/pricing`). The `.html` forms are permanently redirected.
- **llms.txt / llms-full.txt:** copied from `apps/site/dist` and byte-identical
  (172,795 bytes and 3,792,573 bytes, including their URL sets).
- **Search:** Astro ships a Pagefind index (`pagefind/`, 334 files, 3.5 MB) used by the docs
  search buttons. Zola has `build_search_index = false` and does not ship a search index yet;
  the docs search UI is present but non-functional until a Pagefind/Zola index step is added.
  Building a replacement search engine is out of scope for this block.

## Remaining gaps (next blocks)

- The port covers **552 site routes**: every content page, all 211 docs pages, all 10 docs
  section indexes and all 63 blog posts. Sitemap, robots, headers, redirects, 404 and the llms
  files are now generated/copied too.
- Remaining production work: ship the Pagefind search index (or a Zola search step), regenerate
  the sitemap with `--base-url https://up.vocostar.com` and decide whether to restore Astro's
  `lastmod`/priority/video sitemap fields, and deploy/verify the `_redirects` rules on the host.
- The site still loads the DataFast script and the click-goal script exactly as the Astro build
  does. Replacing analytics is out of scope for the page parity gates.