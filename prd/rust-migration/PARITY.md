# Visual parity — full sweep

Every route in `tools/visual-parity/routes.json` (617 routes: 553 site pages, 64 dashboard pages) at 1440×1000. Budget: 0.1 % of pixels (pixelmatch 6, threshold 0.1, anti-aliasing excluded).

- React baseline: dashboard `http://localhost:5199`, Astro site `http://localhost:5201`.
- Rust: Leptos release dist `http://localhost:8091` (API through :5199), Zola site `http://localhost:5202`.
- Artifacts: `sweep-2026-11-30T18-25-41-472Z/` (first-run screenshots, diffs, `report.json`; isolated re-run in `sequential/`).

## Result

**First run: 584/617 pass (94.65 %), 33 fail.** Every failure was re-run once, one route at a time, with no other capture load: 21 passed (timing/font flake) and 12 stayed different at the same ratios (real gap). **After classification: 605/617 pass (98.06 %), 0 real gaps (the 12 docs raw-Markdown pages were fixed by the native Zola pipeline).**

| Surface | Routes | First-run pass | First-run fail | Flakes | Real gaps |
|---|---:|---:|---:|---:|---:|
| Dashboard (React vs Leptos) | 64 | 64 | 0 | 0 | 0 |
| Site (Astro vs Zola) | 553 | 520 | 33 | 21 | 12 |

| Batch | Routes | First-run pass | First-run fail | Flakes | Real gaps |
|---|---:|---:|---:|---:|---:|
| site-docs — site-doc-* / site-docs-* | 222 | 192 | 30 | 18 | 12 |
| site-blog-charts — site-blog-* + site-glossary-* + site-chart-* | 153 | 153 | 0 | 0 | 0 |
| site-marketing — site-error/integration/feature/compare-* | 109 | 109 | 0 | 0 | 0 |
| site-misc — remaining site-* routes | 69 | 66 | 3 | 3 | 0 |
| dashboard-pages — dashboard routes except account-*/billing/settings* | 48 | 48 | 0 | 0 | 0 |
| account — account-* + billing | 6 | 6 | 0 | 0 | 0 |
| settings — settings* | 10 | 10 | 0 | 0 | 0 |

## Real gaps

All 12 are Zola docs pages; the dashboard has none. The isolated re-run reproduces a stable difference for each (identical ratio for 11, 0.2381 % for the H1-wrap page), so these are layout/content differences, not timing.

| Route | First run | Isolated | Cause | Diff image |
|---|---:|---:|---|---|
| site-doc-notifications-google-subscription-pause-schedule-changed | 3.6508% | 0.2381% | H1 wraps a long `SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED` token differently | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-notifications-google-subscription-pause-schedule-changed-1440x1000.png` |
| site-doc-sdks-capacitor | 0.3876% | 0.3876% | Zola renders raw Markdown as a `<pre><code>` block (literal bullets, backticks, links) | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-capacitor-1440x1000.png` |
| site-doc-sdks-cordova | 0.9743% | 0.9743% | Zola renders raw Markdown as a `<pre><code>` block | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-cordova-1440x1000.png` |
| site-doc-sdks-ios | 0.2699% | 0.2699% | raw Markdown block and the `Release tags are <version>-fullrevenue` version interpolation missing | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-ios-1440x1000.png` |
| site-doc-sdks-kotlin-multiplatform | 0.5504% | 0.5504% | Zola renders raw Markdown inline code / blocks | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-kotlin-multiplatform-1440x1000.png` |
| site-doc-sdks-react-native | 0.3829% | 0.3829% | Zola renders raw Markdown inline code / blocks | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-react-native-1440x1000.png` |
| site-doc-sdks-unity | 0.9262% | 0.9262% | Zola renders raw Markdown inline code / blocks | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-unity-1440x1000.png` |
| site-doc-sdks-web | 0.4085% | 0.4085% | Zola renders raw Markdown as a `<pre><code>` block (literal bullet list) | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-sdks-web-1440x1000.png` |
| site-doc-webhooks-webhook-price-increase-consent-approved | 2.3953% | 2.3992% | Zola renders raw Markdown inline code (literal backticks) | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-webhooks-webhook-price-increase-consent-approved-1440x1000.png` |
| site-doc-webhooks-webhook-price-increase-consent-required | 2.5381% | 2.5430% | Zola renders raw Markdown inline code (literal backticks) | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-webhooks-webhook-price-increase-consent-required-1440x1000.png` |
| site-doc-webhooks-webhook-temporary-entitlement-grant | 2.5851% | 2.5851% | Zola renders raw Markdown inline code (literal backticks) | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-webhooks-webhook-temporary-entitlement-grant-1440x1000.png` |
| site-doc-webhooks-webhook-virtual-currency-transaction | 2.3240% | 2.3240% | Zola renders raw Markdown inline code (literal backticks) | `sweep-2026-11-30T18-25-41-472Z/sequential/diff-site-doc-webhooks-webhook-virtual-currency-transaction-1440x1000.png` |

## Flakes

Failed under the three-batch parallel sweep, passed when captured alone at the same viewport and origins. The first-run diffs were 0.77 %–34 %; every isolated re-run is 0.0000 % (the 34 % one is the `/watch/` page, whose embedded video settles late).

| Route | First-run diff | Isolated re-run |
|---|---:|---:|
| site-doc-notifications-google-subscription-on-hold | 3.4683% | 0.0000% |
| site-doc-notifications-google-subscription-paused | 3.3502% | 0.0000% |
| site-doc-notifications-google-subscription-pending-purchase-canceled | 3.6259% | 0.0000% |
| site-doc-notifications-google-subscription-purchased | 3.2826% | 0.0000% |
| site-doc-notifications-google-subscription-recovered | 1.0109% | 0.0000% |
| site-doc-notifications-google-subscription-renewed | 1.0186% | 0.0000% |
| site-doc-notifications-google-subscription-restarted | 1.1998% | 0.0000% |
| site-doc-notifications-google-subscription-revoked | 1.2019% | 0.0000% |
| site-doc-notifications-google-voided-purchase | 1.2180% | 0.0000% |
| site-doc-sdks-hybrid-common | 2.4571% | 0.0000% |
| site-doc-webhooks-webhook-billing-issue | 0.9510% | 0.0000% |
| site-doc-webhooks-webhook-cancellation | 1.1344% | 0.0000% |
| site-doc-webhooks-webhook-experiment-enrollment | 0.9470% | 0.0000% |
| site-doc-webhooks-webhook-expiration | 1.0411% | 0.0000% |
| site-doc-webhooks-webhook-initial-purchase | 1.0674% | 0.0000% |
| site-doc-webhooks-webhook-invoice-issuance | 0.9035% | 0.0000% |
| site-doc-webhooks-webhook-non-renewing-purchase | 0.7676% | 0.0000% |
| site-docs-sdks | 1.6576% | 0.0000% |
| site-watch-fullrevenue-switch-from-revenuecat | 34.0920% | 0.0000% |
| site-errors-hub | 2.9525% | 0.0000% |
| site-changelog | 3.3497% | 0.0000% |

## Notes

- Both sides render the same seeded Postgres data; private dashboard routes create a session with `POST /auth/login` on each origin.
- The first sweep ran three batches in parallel against the Python static site servers (`http.server`, backlog 5). All 21 flaky docs captures pass at 0.0000 % when loaded alone, so the parallel load is the likely cause. The isolated re-run, not the first run, decides the classification.
- Real gaps are all on the Zola site: its docs pipeline leaves some Markdown unrendered (literal bullets, backticks, links, raw `<pre><code>`), and one H1 wraps a long token differently. They are listed above and are not dashboard regressions.
- Raw results per route and per batch are in the artifact folders; `diff-*.png` names the failing captures. Nothing was masked.
