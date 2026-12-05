# FullRevenue dashboard (Rust)

The dashboard rewritten in Rust: a **Leptos 0.8 client-side WASM SPA** built and served by
[Trunk](https://trunkrs.dev). It is standalone — its own `[workspace]`, its own `Cargo.lock` and
target directory — and shares nothing with the React dashboard at build time. The React dashboard is
the reference: markup, class names, CSS and behaviour are copied from it while this one grows.

So far it has the **sign-in page, the app shell, the Overview, the Customers list and customer
page, the three catalog lists, the Charts page, the Paywalls list with its template gallery, every
project settings tab, the Webhooks list and delivery log, the Ads pages (Overview, Rewards and
Google AdMob), Account settings, FullRevenue AI, the project Auth page, the Integrations
catalogue with its partner and Zendesk pages, Scheduled Data Exports, and the Analytics Attribution
and Benchmarks pages** (blocks B3–B10 of `prd/rust-migration/PRD.md`), wired to the real API.
Every page is pixel-identical to its React counterpart at 1440×1000 and 390×844
(`tools/visual-parity`).

## Requirements

- Rust 1.95+ with the `wasm32-unknown-unknown` target (`rustup target add wasm32-unknown-unknown`).
- Trunk 0.22 (`cargo install trunk`); `wasm-opt` is downloaded by Trunk on the first build.
- A running FullRevenue API. In development the React e2e server on `http://127.0.0.1:5199` serves it,
  with the seeded account `e2e@fullrevenue.test` / `e2e-password-1`.

## Run

```sh
cd apps/dashboard-rust
trunk serve
```

Open <http://127.0.0.1:8091>. Sign in and the app opens the first project's Overview at
`/projects/<id>/overview`; a full page reload on that URL works (Trunk answers unknown paths with
`index.html`).

Port **8091** is set in `Trunk.toml`. On the maintainer's machine 8080 belongs to an unrelated
process, so 8091 is the default here; `trunk serve --port 8080` still works anywhere else.

Trunk proxies the API to the development server, same-origin, so the session cookie travels with
every request:

| Path | Backend |
|---|---|
| `/auth` | `http://127.0.0.1:5199/auth` |
| `/v1` | `http://127.0.0.1:5199/v1` |
| `/v2` | `http://127.0.0.1:5199/v2` |
| `/rcbilling` | `http://127.0.0.1:5199/rcbilling` |
| `/agents` | `http://127.0.0.1:5199/agents` |

Nothing else is proxied, so client-side routes stay in the SPA. Point the proxies at another server
by editing `[[proxy]] backend` in `Trunk.toml`.

Other commands:

```sh
trunk build --release                  # production bundle in dist/
CARGO_TARGET_DIR=/tmp/fr-target cargo build --target wasm32-unknown-unknown
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

## Routes

| Route | Page |
|---|---|
| `/login` | Sign in (`pages/Auth.tsx`) |
| `/signup` | Create an account, or the closed sign-up card of a self-hosted server |
| `/` | Redirect: first project's Overview, else `/login` |
| `/projects/:id/overview` | Overview |
| `/projects/:id/customers` | Customers list |
| `/projects/:id/customers/:app_user_id` | Customer page |
| `/projects/:id/product-catalog/offerings` | Offerings list |
| `/projects/:id/product-catalog/products` | Products list |
| `/projects/:id/product-catalog/entitlements` | Entitlements list |
| `/projects/:id/charts` | Redirect to `/charts/revenue` (search kept) |
| `/projects/:id/charts/:chart` | Chart detail: rail, controls, plot, summary table and tabs |
| `/projects/:id/paywalls` | Paywalls list, and the empty state's three starts |
| `/projects/:id/paywalls/templates` | Template gallery: filters, ten cards, phone previews |
| `/projects/:id/experiments` | Experiments list and empty state |
| `/projects/:id/experiments/new` | New experiment form |
| `/projects/:id/experiments/:experiment_id` | Experiment detail, actions and results |
| `/projects/:id/experiments/:experiment_id/edit` | Edit experiment |
| `/projects/:id/ai` | FullRevenue AI: history rail and welcome composer |
| `/projects/:id/ai/:conversation_id` | One AI conversation: messages, tool cards, composer |
| `/projects/:id/funnels` | Funnels and purchase links |
| `/projects/:id/funnels/:funnel_id` | Funnel builder: steps, live preview, properties |
| `/projects/:id/settings` | Project settings, General tab |
| `/projects/:id/settings/:tab` | Project settings tab (`general`, `ai`, `benchmarks`, `brand`, `audit-logs`, `blocked-customers`, `collaborators`, `verified-metrics`, `domains`, `export`) |
| `/projects/:id/auth` | Project Auth: hero, provider list, sign-in snippets and recent sign-ins |
| `/projects/:id/integrations` | Integrations catalogue: category rail, search and cards |
| `/projects/:id/integrations/:type` | One partner: connection form, event settings and deliveries |
| `/projects/:id/integrations/zendesk` | Zendesk sidebar app: install state and setup steps |
| `/projects/:id/integrations/exports` | Scheduled data exports: list, empty state and status |
| `/projects/:id/integrations/exports/new` | New data export: destination, tables, columns and schedule |
| `/projects/:id/integrations/exports/:export_id` | One export: settings, runs, Run now, edit and delete |
| `/projects/:id/attribution` | Revenue by campaign: ranges, group-by, spend/ROAS, CSV and links |
| `/projects/:id/benchmarks` | Benchmark sharing, own metrics and peer deciles |
| `/projects/:id/integrations/webhooks` | Webhooks list, status and empty state |
| `/projects/:id/integrations/webhooks/new` | New webhook: endpoint, auth, environment, events |
| `/projects/:id/integrations/webhooks/:webhook_id` | Webhook, deliveries and delivery drawer |
| `/projects/:id/integrations/webhooks/:webhook_id/edit` | Edit webhook: same form without the secret dialog |
| `/projects/:id/ads` | Ads Overview: cards, daily chart, breakdowns, period/app/sandbox |
| `/projects/:id/ads/rewards` | Ads Rewards: server-side verification, rules and ledger |
| `/projects/:id/integrations/admob` | Google AdMob connection, OAuth client and callback URL |
| `/projects/:id/integrations/apple_search_ads` | Apple Search Ads campaign report (the panel alone; React's partner page wrapper is not ported) |
| `/account` | Redirect to `/account/general` |
| `/account/general` | Account profile, Stripe accounts, sign out and danger zone |
| `/account/security` | Password, two-factor authentication, sessions and OAuth tokens |
| `/account/notifications` | Alert emails and the per-project performance email matrix |
| `/account/interface` | Theme and tint selection |
| `/account/date-and-region` | First day of the week, sample date and display currency |
| `/account/billing` | Billing, owned/member projects (self-hosted and Cloud states) |
| `/projects/new` | Create a project |
| `/projects/receive` | Receive a project: import token and live moves |
| anything else | Back to `/` (React's `<Route path="*">`) |

## What is wired

- **Auth**: `GET /auth/config` decides whether a form is shown, so a signed-out browser never asks
  the 401 of `/auth/me` and the console stays clean. `POST /auth/login` (`{email, password}`,
  same-origin cookie), `POST /auth/login/2fa` (`{challenge, code}` or `{challenge, recovery_code}`),
  `POST /auth/signup` (`{email, password, name, project_name, ref}`), `GET /auth/me` (projects,
  email banner), `POST /auth/logout`, `POST /auth/email/verify/resend`. The `?next=` destination is
  kept across sign in and sign up, and only same-site paths are accepted.
- **Overview**: `GET /v2/projects/{id}/metrics/overview?environment=…` for the six cards and
  `GET /v2/projects/{id}/metrics/history?metric=…&days=…&environment=…` for the change and the
  sparkline of each. The period selector (7D, 28D, 90D, 12M) and the sandbox switch refetch like
  React's, and the card values follow the same rule (stock metrics keep the overview value; flow
  metrics follow the window at 7, 90 and 365 days). Errors show React's banner with Retry.
- **Ask bar**: `GET /v2/projects/{id}/ai` picks the live bar or the "AI is off on this server" button
  React shows; `/` focuses the field from anywhere on the page (unless a field already has the keys).
  Submitting posts the first question, waits for the stored answer and opens the conversation
  page.
- **Growth insights**: `GET /v2/projects/{id}/ai/insights` (weekly recommendations, the empty state
  before the week is written, the email-digest switch through `POST /auth/me`, and
  `POST …/ai/insights/refresh` behind Write insights/Refresh). The list of insights is rendered too,
  with React's number, change and "Do" markup.
- **Recent transactions**: `GET /v2/projects/{id}/transactions?limit=8&environment=…` with the same
  table, tags (Trial, Initial, Renewal, Refund, One-time, Granted), country flags, short ids, product
  names (from `GET …/products?limit=100&expand=items.indicative_price` and
  `GET …/entitlements?limit=100&expand=items.product`, including the promotional `rc_promo_…` name),
  relative times, revenue, loading skeleton, empty state and Show more.
- **Setup health**: `GET /v2/projects/{id}/setup_health` with the same rows: Test Store, store
  notifications with the live gold dot and "Last received …", missing credentials, failing webhooks,
  the severity dots, and the Apps →/Fix →/Add → links.
- **Customers list**: `GET /v2/projects/{id}/customer_lists` (list, search, sort, rules, cursor) and
  `GET /v2/projects/{id}/audiences` for the rail; the four summary cards and the exact-count note,
  the search box, the condition builder (`components/conditions.tsx`), Apply/Clear, the built-in
  lists (All, Active, Sandbox, Non-subscription, Expired), the sortable table with the hide-ids
  toggle (remembered in `localStorage`, like React), the pager, `GET …/customer_lists/export` for
  Export all, and the Save audience dialog (`POST /audiences`).
- **Catalog lists**: `GET /v2/projects/{id}/offerings?expand=items.package.product`,
  `…/products?expand=items.indicative_price&expand=items.store_details`,
  `…/entitlements?expand=items.product`, `…/apps` and `…/store_prices` (every page, 100 at a time).
  The Offerings page has the default-offering bar, the Active/All/Inactive filter, the gold Default
  tag, the package count and the row actions (Make default, Make inactive/active; Duplicate and
  Delete are later blocks); Products is grouped by app with the price/name over the store identifier,
  store status, entitlements, the price-source line and the app's Import/New buttons; Entitlements
  lists the product count with the Archived tag, the filter and a working New entitlement dialog.
- **Customer page**: `GET /v2/projects/{id}/customers/{user}?expand=attributes`, `…/customer_summaries`,
  `…/subscriptions`, `…/purchases`, `…/events` (with Show paywall events), `…/attribution`,
  `…/virtual_currencies` and the project catalog (`entitlements`, `offerings`, `products`,
  `virtual_currencies`). It renders the header and five stats, entitlements, subscriptions,
  one-time purchases, the event timeline with its JSON body, customer details, the current offering,
  in-app currency balances, attribution, grouped attributes and the delete panel — plus the Grant
  entitlement, Offering override, Set an attribute, Adjust balance, Delete customer and Revoke grant
  dialogs, all calling the same endpoints as React.
- **Charts**: the rail (groups, search, saved charts) and the page for every built-in chart from
  `packages/core/src/charts/catalog.ts`. `GET …/charts/{chart}` and `…/options`, plus
  `…/chart_annotations` and `…/saved_charts`. The URL carries range, resolution, segment, filters,
  selectors, environment, comparison, type, measure and tab, and every control writes it with
  React's rules. The page renders the head actions, the sandbox banner, the controls, the active
  filter chips, the measure picker (one unit group at a time), the summary cards with comparison
  deltas, React's SVG plot (columns, lines, stacks, crosshair, tooltip, click/shift-click selection),
  the Summary table with the previous period, the Customers tab (`…/charts/{chart}/customers`, with
  Export all), the Annotations tab (list and empty state), and the cohort tables for the three
  cohort charts — including the heat shading, incomplete/predicted cells, the details tabs and the
  "Computed …" footer.
- **Paywalls**: `GET …/paywalls?limit=100&expand=items.offering`, then one
  `GET …/paywalls/{id}?expand=components&expand=offering` per row so "Published" and "Published,
  with changes" are told apart, plus `GET …/paywalls/ai` for the Generate card. The list renders
  the empty state's phone drawing and three starts, or React's table (name, offering, status,
  published date) with the New paywall menu; a row (or Enter on it) opens the editor. The gallery has
  the four filter groups and their URL state, the offering preview select, the count, the filtered
  empty state, and the ten template cards with their badges, description, evidence and phone preview.
- **Paywall editor** (first slice): `/projects/{id}/paywalls/{paywallId}` loads
  `GET …/paywalls/{id}?expand=components&expand=offering`, the active offerings with their packages
  and products, the catalog products and `GET …/paywalls/ai`. It renders React's shell (editable
  name and publication tag, offering summary or Attach to offering, undo/redo, Generate with AI
  when a model exists, Save draft, Publish, the actions menu), the Design / Localizations / JSON
  tabs with the locale, light/dark, intro-offer and "No problems" controls, the layer tree built
  from the component JSON (groups for tabs, carousel pages and countdown states), the scaled phone
  preview, and the property panel. The preview runs React's captured Trial timeline markup at the
  editor phone width (height-fitted, 260–360 px): clicking a component selects it and shows the
  focus outline, and clicking a tree row selects the same component. The panels cover the initial
  root stack, text (copy, font size/weight/alignment, size, padding, margin), image (URL, fit,
  mask) and the paywall background colour; visibility is shared by all three. Edits update the
  document, the JSON tab and the tree label, and feed a 100-step undo/redo history; Save draft
  PATCHes the draft with the revision guard and Publish saves then calls the publish action.
- **Apps**: `GET …/apps` (every page), `GET …/setup_health` and one
  `GET …/apps/{id}/public_api_keys` per row. The table renders the store tile and label, the app id
  and bundle/package id with their copy buttons, the public SDK key masked with reveal/copy and the
  setup state (Ready, Add in-app purchase key, Notifications failing, Waiting…), plus the SDK
  compatibility panel (empty state, or platform/package/version/support with the caveats and every
  build). Add app is a working dialog: the eight stores, bundle/package validation, `POST …/apps`
  and navigation to the new app; `?add` (from the Overview checklist) opens it. Empty, loading and
  error states match React.
- **API keys**: `GET …/apps` and the public key of each app in the public-keys panel, then
  `GET …/api_keys?limit=100` for the secret keys. The list renders prefix, permissions summary
  (with every permission in the title), created date and last use, with the row actions menu. New
  secret key creates a full-access or custom key (`POST …/api_keys`, the permission groups and
  per-resource None/Read/Read & write selects), shows the plaintext key once with a ready-to-run
  cURL, and Revoke key deletes it (`DELETE …/api_keys/{id}`) behind a confirmation. The empty,
  loading and error states match React.
- **App configuration** (read view): `/projects/{id}/apps/{appId}` loads `GET …/apps/{id}`,
  `…/store_settings`, `…/public_api_keys` and the app's products. It renders the header and store
  label, the setup checklist with credentials/notifications/SDK lines, App details (name, bundle or
  package id, custom URL scheme), the Test Store "Nothing to configure" and test-purchase form, the
  Apple in-app purchase and App Store Connect key sections, Google service account and Amazon
  shared key sections, credential status for Stripe/Paddle/Roku/Galaxy, the notification URL with
  its live status, rejected-request note, steps, forward URL and track-new checkbox, the More
  settings disclosures and public key, the SDK setup tabs and snippets, the sample apps, the REST
  identifier and the delete panel. Every write control keeps React's markup and is inert (a later
  block).
- **Web**: `GET …/web` for the Stripe apps as web providers, the hosted-pages base and the four-step
  checklist; `GET …/apps/{id}/web_products` for the web products. The page renders the provider
  table (public key, Stripe connection mode, saved web config, row menu), the empty state, where
  the pages live, the "Start selling on the web" steps with their done/next state and actions, and
  the web products table or empty note. Add web provider reuses the working Add app dialog for
  Stripe. The web config dialog covers checkout name/logo, the colour/radius theme editor and
  presets, legal/support links, success behaviour, the redemption deep-link scheme and the app
  store links; the web product dialog covers create-in-Stripe or link-an-existing-price, type,
  price/period/trial and entitlements.
- **Web discounts**: `GET …/web_discounts` (every page) for the coupon list with its codes,
  redemptions, expiry and status. Create discount posts `POST …/discounts` with percentage or
  fixed amount, duration, eligibility, products, redemption limit, expiry and codes, then adds the
  codes with `POST …/discounts/{id}/discount_codes`; the row menu adds codes, enables/disables
  (`POST …/actions/enable|disable`) and deletes (`DELETE …/discounts/{id}`). The empty state,
  loading and error states match React.
- **Funnels and purchase links**: `GET …/funnels`, `GET …/purchase_links`, `GET …/funnels/ai` and
  `GET …/web`. The page renders the no-Stripe warning, the funnel list (status, URL, 30-day views
  and purchases, updated) or the empty state with its three starting points and feature cards, then
  the purchase-link list or its empty state. "Create web funnel" posts `POST …/funnels` (starter,
  blank, or `POST …/funnels/generate` for AI) and opens the builder route; purchase links create
  and edit through `POST/PATCH …/purchase_links`, with copy/open/enable/disable/delete actions.
  The **funnel builder** (`GET …/funnels/{id}`, `…/preview_data`, `PATCH …/funnels/{id}`,
  `POST …/actions/publish|unpublish`, `DELETE …/funnels/{id}`) renders the step list with
  add/duplicate/delete/move, the live preview in the phone iframe (the ported `renderFunnelPage`
  document), the selected step's content, answers, paywall and theme sections, Save draft,
  Publish and the delete/unpublish dialogs.
- **Lifecycle / Customer Center**: `GET/POST …/customer_center_config` with the support email and
  display switches, both screens and their ordered paths (button text and type details), path
  counts and the Save/Reset configuration actions. Support edits and visibility switches update the
  document and Save posts it back; Reset stores the default. Path details, translations, appearance,
  localization and preview are later blocks.
- **Lifecycle / Support**: the help-desk cards and the `support_summaries`/`support_summary` cURL
  panel, the Customer Center support settings (email, whether customers can create tickets, who can,
  ticket detail fields) saved through `customer_center_config`, and the open/closed/all ticket list
  with Close/Reopen through `POST …/support_tickets/{id}`.
- **Lifecycle / Retention**: `GET …/apps/{id}/retention_messaging` per App Store app and
  `GET …/retention_offers`. The Apple tab renders the approval banner, the In-App Purchase key and
  Apple ID state, request stats, messages, default-message and real-time-rule forms, the real-time
  URL and sync actions; the Customer Center tab lists the cancellation and refund offers. The enable
  switch and Apple ID save are wired.
- **Lifecycle / Refund Control**: `GET …/refund_control`, `…/refund_control/stats?days=28` and
  `GET …/refund_requests?limit=20`: the refund-rate/amount/request cards, the four policy templates,
  the ordered policies with their conditions and refund preferences, the default policy, consent
  and the recent requests table. Editing policies is a later block.
- **Lifecycle / Payment recovery**: `GET …/payment_recovery`, `…/stats?days=&environment=` and
  `…/cases?environment=&status=`: the period and sandbox controls, the four result cards, the case
  list/empty state and "How money is counted". The settings dialog and test sends are later blocks.
- **Lifecycle / Win-back**: `GET …/winback_campaigns`; the campaign table (status, churn window,
  sent/opened/clicked/reactivated/revenue) or the first-campaign empty state. The editor
  (`/winback/new`, `/winback/:id`) is a later block and shows a placeholder.
- **Targeting**: `GET …/targeting_rules`, `GET …/audiences` and the project's offerings. The page
  renders the Live/Scheduled/Inactive tabs with their counts, the ordered rule cards as sentences
  ("If customer matches … then show …"), the default-offering select, and the Audiences tab. New
  rule opens a working dialog (name, audience, offering, placements and start/end dates); rules can
  be edited, turned on/off, duplicated, moved with the menu and deleted, and a new rule starts off.
- **Experiments**: `GET …/experiments` and the offerings for the variant names. The empty state has
  the six starter categories and the start-from-scratch / FullRevenue AI buttons; the New experiment
  menu links to the form. With experiments, the enrollment-order list and the stopped table render.
  The **form** (`GET …/experiments/{id}`, offerings, audiences, targeting rules,
  `POST …/experiments[/{id}]`, `POST …/actions/start`, `POST …/actions/estimate`) renders Details,
  metrics, Markdown notes/preview, variants/placements, enrollment, audience conditions and the
  save/start footer. The **detail** (`GET …/experiments/{id}` and
  `GET …/experiments/{id}/results?environment=`) renders the status, setup, variants, notes, Start/
  Resume/Pause/Stop, edit/duplicate/delete, and the guidance, variant KPIs and metric table with
  95% intervals, lift and chance to beat the control.
- **FullRevenue AI**: `GET …/ai` for availability, greeting, role, write access and the reason;
  `GET/POST …/ai/conversations` for the history rail (search, rename, delete), the welcome
  composer, the fake-model answer and the conversation list. `GET …/ai/conversations/{id}` loads
  the stored messages, which render as user bubbles, Markdown answers, tool cards and approval
  cards. Sending posts the AI SDK request to `POST …/ai/conversations/{id}/chat` (SSE), waits for
  the answer, then reloads the stored conversation; the Overview Ask bar starts a conversation the
  same way and opens it. The empty AI page and its 390px layout are the parity reference.
- **Ads / Overview**: `GET …/ads/overview?range=&environment=&app_id=` for the six cards and their
  previous-period changes, the daily plot (`chart_plot`, with Ad revenue, Impressions, eCPM and
  With subscriptions), the five breakdown tables (network, format, placement, ad unit, mediator)
  with the AdMob hint, the period (7D/28D/90D/12M), app and sandbox controls, the unconverted-currency
  banner, and React's first-run setup steps when the project has no ad events. The sparklines and
  the daily chart reuse the existing SVG plot; the chart's last point is drawn as the current period.
- **Ads / Rewards**: `GET …/ads/admob` for the callback URL, `GET …/ads/reward_rules` for the ordered
  rules with their grant sentences, and `GET …/ads/reward_verifications?limit=25[&status=]` for the
  ledger. The Swift/Kotlin snippets switch, rules toggle through
  `POST …/ads/reward_rules/{id}`, move through `POST …/ads/reward_rules/actions/reorder` and delete
  through `DELETE …/ads/reward_rules/{id}`; the ledger renders status tags, sandbox marks and what
  each verification granted.
- **Ads / AdMob**: `GET …/ads/admob` for the connection state (Status, AdMob account, Last loaded,
  OAuth client), the own-client disclosure with the redirect URI and client fields, and the
  rewarded-ad callback URL. The connected state also renders the ad unit table. The connect,
  refresh and disconnect actions are not wired (see the gaps).
- **Account settings / General**: `GET /auth/me`, `POST /auth/me` for the name,
  `POST /auth/email/change` / `DELETE /auth/email/change` for the pending email, and
  `GET /auth/stripe_accounts` for the read-only Stripe accounts table or its empty state. Log out
  calls `/auth/logout`; Log out of all sessions calls `/auth/logout/all`. Account settings uses
  its own sidebar with the project switcher kept, exactly like `AccountLayout.tsx`.
- **Account settings / Security**: `POST /auth/password/change`, `GET /auth/sessions`,
  `POST /auth/sessions/revoke_others` and `DELETE /auth/sessions/{id}`, `GET /auth/oauth_tokens`
  and `DELETE /auth/oauth_tokens/{id}`. The two-factor section renders the status, recovery code
  count and the setup dialog (password, QR, secret and code form) but does not finish setup.
- **Account settings / Notifications**: the global switches come from `/auth/me`
  (`alert_emails`, `integration_alert_emails`, `insights_emails`, `product_emails`); the
  per-project matrix comes from `GET /auth/notifications` and saves through
  `PUT /auth/notifications/{project_id}` (weekly summary, experiment results, anomaly alerts and
  sensitivity). The Cloud-only setup-help section and the insights row follow the account features.
- **Account settings / Interface**: `POST /auth/me` for `theme` and `tint`; the selected theme is
  applied with `data-theme`, and a tint replaces the accent tokens, both globally through the shell.
  The three theme previews, six tints, custom colour, reset, swatches and the WCAG contrast note
  match React.
- **Account settings / Date and region**: `POST /auth/me` for `week_start` and `display_currency`,
  `GET /auth/fx?currency=` for a non-USD rate, the seven-day preview, the sample DateField and the
  formatted example amount.
- **Account settings / Billing**: `GET /auth/account/projects` for the Owned projects and member
  tables, and on Cloud with billing enabled `GET /v2/billing` for the state card (building, live,
  paused, Pro, Enterprise), the revenue meter, plans, tracked revenue by project and invoices.
  Start Pro posts `/v2/billing/checkout` and Manage billing/Payment methods post
  `/v2/billing/portal`, then follow the returned Stripe URL. A self-hosted server shows React's
  "Billing is only on FullRevenue Cloud" banner and the same project tables.
- **New project**: `POST /v2/projects` with the name, then `/auth/me` is read again and the new
  project's Overview opens. The empty-name/100-character validation, Create project, Receive a
  project link and Cancel match React.
- **Receive a project**: `GET /v2/imports` for the moves into this server and
  `POST /v2/imports/tokens` for the one-time import token, with React's token banner, copy button,
  CLI block, live/importing rows and Open links.
- **Project settings**: `GET/POST /v2/projects/{id}` for the General tab (name, project ID with
  Copy, transfer behaviour with the optional sandbox behaviour, sandbox testing access and its
  allowlist, transfer ownership, delete project, the unsaved-changes bar), `GET/POST …/brand` and
  `GET/POST/DELETE …/fonts` for the Brand tab (colour and gradient presets with their add/edit/
  delete dialogs, and font upload), and `GET …/blocked_customers?limit=50&search=…` with
  `POST …/blocked_customers` / `DELETE …/blocked_customers/{id}` for the Blocked customers tab
  (search, Load more, block and unblock dialogs). The page carries RevenueCat's ten tab entries in
  order; Benchmarks is shown when the account has the Cloud feature.
- **Project settings, remaining tabs**: `GET …/audit_logs` (date filter and Load more);
  `GET/POST/DELETE …/collaborators` and `GET/POST/DELETE …/invites` (roles, resend, revoke, invite
  dialog, leave/remove); `GET/POST …/verified_metrics`, its production overview and 28-day
  histories, metrics order/visibility, project details, custom domain and preview;
  `GET/PUT …/web_domain` and its verify action; `GET/POST …/exports` and `GET …/move`;
  `GET/POST …/ai/settings` with the model and daily usage; and
  `GET/POST …/benchmarks/settings` with the category list.
- **Webhooks**: `GET …/integrations/webhooks` and `GET …/webhooks` (paused state),
  `GET …/setup_health` (failing delivery) and `GET …/apps` for the list; one
  `GET …/integrations/webhooks/{id}` and `GET …/webhooks/{id}/deliveries?limit=25[&status=]` for the
  detail page. The list renders loading, empty, error and the table with environment, app, event
  count and Healthy/Paused/Failing. The detail renders the URL, pause switch, environment, events,
  signature note, creation date and ID; Send test event, Retry, the delivery status filter,
  Refresh and Load more are wired. The delivery drawer loads
  `GET …/webhooks/{id}/deliveries/{delivery}` and renders the request method/URL/headers/body, the
  cURL, every attempt with status/latency/response, the signature, and Copy as cURL / Retry now.
  Delete webhook and its confirmation are wired too. The New and Edit forms have the name, URL,
  Authorization value (with show/hide and the saved-value remove box), environment, app, All/selected
  event modes with the three event groups and Select all/Clear, validation and server errors. A new
  webhook opens React's one-time signing-secret dialog with the Node.js verification snippet, then
  opens the delivery log; edit saves back to the same page.
- **Project Auth**: `GET …/auth/settings`, `GET/POST …/auth/providers` (create, edit, enable and
  disable, delete), `POST …/auth/providers/{id}/actions/test` for the token tester and
  `GET …/auth/identities?limit=20` for recent sign-ins. The Firebase/OpenID Connect dialog keeps
  React's fields, per-field errors, audiences parsing and JWKS/discovery handling; the snippets
  switch between curl, Swift, Kotlin and JavaScript.
- **Integrations**: `GET …/integrations/catalog`, every page of `GET …/integrations/partners` and
  `GET …/apps`; the rail counts (all/active/category), search and React's card order. One partner
  page renders the catalogue-driven form (text, secret with its saved hint and remove box, select,
  checkbox, Adjust tokens and conditional `when` fields), the environment/app/paywall/event-name
  settings, and Save or Connect through `POST …/integrations/partners[/{id}]` with the server's
  field errors. Connected partners have the deliveries switch, status line, Send test event,
  Disconnect, the `?status=` delivery log with Retry/Replay/Load more, and a delivery drawer from
  `GET …/partners/{id}/deliveries/{delivery}`. The Zendesk page marks the sidebar app installed or
  removed with `POST`/`DELETE …/partners`; the Intercom inbox setup panel is not ported.
- **Scheduled data exports**: `GET …/integrations/exports`, `GET …/exports/columns`, `POST
  …/exports[/{id}]`, `DELETE …/exports/{id}`, `POST …/exports/{id}/actions/run`,
  `POST …/exports/{id}/actions/check` and `GET …/exports/{id}/runs?limit=50`. The list has the
  empty state and the status table; the form covers every destination (S3, R2, GCS, Azure, email),
  secrets with saved hints, the table and per-column picker, format/gzip/split, schedule, rows and
  environment, and the server's field errors. The detail page has Run now, Check bucket/container,
  the enabled switch, Edit, Run a full export now, Delete, the key/value summary and the run history
  with each file. Create/edit/run/refresh/delete were exercised through the UI.
- **Attribution**: `GET …/attribution/report?group_by=&start_date=&end_date=[&media_source=]` with
  React's 30D/90D/12M/custom ranges, group-by (media source, campaign, ad group, keyword), media
  source filter, summary cards, the full table with D0/D7/D30 revenue and per-customer values,
  local spend/ROAS stored in `localStorage`, the chart and Customers links, and the client-side CSV.
  The empty, no-attribution, incomplete-day and error states are rendered.
- **Benchmarks**: `GET/POST …/benchmarks/settings` and
  `GET …/benchmarks?category=&platform=&country=` for the sharing panel (admin-only category and
  share actions) and the shared view: own values, sample sizes, peer deciles and the hairline track,
  standings, opportunity card and chart links. The category/platform/country filters update the
  URL. The sharing flow and the own-metrics view were exercised through the UI.
- **Catalog details and editors**: `GET …/offerings/{id}?expand=package.product`,
  `POST …/offerings[/{id}]`, `POST/DELETE …/packages[/{id}]`, the package
  `attach_products`/`detach_products` actions, `GET …/products?expand=…` (with
  `GET …/products/{id}/prices` and `GET …/store_prices`), the product
  `archive`/`unarchive`/`delete`/`edit` actions, `GET …/entitlements?expand=items.product` with
  attach/detach, `GET/POST/DELETE …/virtual_currencies[/{code}]` plus archive/unarchive, and the
  Product editor's apps, store-price sync and `product_edits` list. The Offering detail page has
  Packages and Metadata (JSON editor) tabs, per-app product rows and paywall/web/targeting links;
  the Offering editor has identifier/display name, package cards with one product per app, add/
  remove, the pinned save bar and the dirty-state discard dialog. Product and entitlement details
  render their key facts and tables, archive/delete/edit dialogs and the REST identifier. Virtual
  currencies create, edit, archive/unarchive and delete. Create/edit/delete were exercised through
  the UI for offerings and currencies; the product/entitlement dialogs were opened and checked.
- **Shell**: brand, project switcher (projects, New project, Receive a project, Account settings,
  Sign out, closes on an outside click), RevenueCat's navigation in order with its groups, the top
  bar (breadcrumb, search, FullRevenue AI, docs, light/dark), the email-verification banner and the
  mobile sidebar sheet.

## Parity and its proof

`styles/tokens.css`, `styles/app.css`, `styles/analytics.css`, `styles/catalog.css`,
`styles/store.css`, `styles/settings.css` and `styles/web.css` are byte-for-byte copies of
`design/tokens.css`, the React dashboard's `app.css`, `pages/analytics/analytics.css`,
`pages/catalog/catalog.css`, `pages/catalog/store.css`, `pages/settings/settings.css` and
`pages/web/web.css` (`md5sum` equal); `styles/index.css`
imports all seven. The pages use the same class names, so the two apps render the same pixels: in
`tools/visual-parity`, `--only overview --viewports 1440x1000,390x844` and `--only customers
--viewports 1440x1000,390x844` report **0.0000–0.0006%** diff, `--only customer-detail` **0.0035%**,
and so do `--only login` and `--only signup`. The charts page and its two extra routes
(`--only charts`, `--only chart-detail` for `/charts/mrr`, `--only chart-cohort` for
`/charts/subscription_retention`) report **0.0000%** at both viewports. The paywalls list
(`--only paywalls`) reports **0.0000%** at both viewports with both the seeded empty state and a
paywall row, the template gallery (`--only paywall-templates`, 1440×1000) **0.0000%**, the editor
(`--only paywall-editor`, a temporary seeded Trial timeline paywall) **0.0000%** at 1440×1000 and
390×844, the Apps list (`--only apps`) **0.0000%** at both viewports, the API keys page
(`--only api-keys`) **0.0000%** at both viewports, the Test Store app page (`--only app-detail`,
1440×1000) **0.0000%**, the Web, Web discounts and Funnels pages (`--only web`,
`--only web-discounts`, `--only funnels`) **0.0000%** at both viewports, and all six Lifecycle pages
(`--only lifecycle-customer-center`, `lifecycle-support`, `lifecycle-retention`,
`lifecycle-refund-control`, `lifecycle-payment-recovery`, `lifecycle-winback`) **0.0000%** at
1440×1000. Support and Win-back are also **0.0000%** at 390×844. Targeting and Experiments
(`--only targeting`, `--only experiments`) are **0.0000%** at both viewports. The Ads pages
(`--only ads`, `--only ads-rewards`, `--only ads-admob`) are **0.0000%** at both viewports; the
Rewards and AdMob captures strip the e2e port from the callback URLs on both sides with a `prepare`
eval. The five Account settings pages (`--only account-general`, `account-security`,
`account-notifications`, `account-interface`, `account-date-region`) are **0.0000%** at both
viewports; the security capture keeps only the current session row with a `prepare` eval because
each parity login adds one. Billing, New project and Receive a project (`--only billing`,
`new-project`, `receive-project`) are **0.0000%** at both viewports. A temporary experiment (form,
detail, both viewports) and a starter funnel (builder, both viewports) were **0.0000%** with a
temporary `prepare` that strips the e2e port from the funnel URL; the fixtures and their routes
were removed after the capture. FullRevenue AI (`--only ai`) is **0.0000%** at both viewports on
the settled empty/history state. Project Auth (`--only auth-page`), the Integrations hub
(`--only integrations`) and the Slack partner page (`--only integration-partner`) are **0.0000%**
at both viewports on the empty/seeded state. Scheduled data exports (`--only exports`),
Attribution (`--only attribution`) and Benchmarks (`--only benchmarks`) are **0.0000%** at both
viewports. A temporary email export made the detail page **0.0000%** at both viewports; the fixture
and its temporary route were removed. The new-export form was checked with a temporary full-page
capture and matched apart from a one-glyph rasterisation mark (0.0014% at 1440, 0.0061% at 390).
The catalog details and editors are **0.0000%**: offering detail, new offering, edit offering,
product detail, entitlement detail, in-app currencies and the Product editor at 1440×1000;
offering detail and product detail at 390×844. An App Store product detail (with the Prices by
territory panel) was also **0.0000%** at 1440×1000 with a temporary route. `catalog-offerings` and
`overview` regressions are **0.0000%** at both viewports. A fake-model turn (question, tool card, Markdown answer) was
created through the real SSE API and checked manually; its streaming tokens are dynamic, so no
masked route was kept. The app page generates
React's random `test_user_…` id at mount, so the harness fills `#tp-user` with the same value on
both sides before the capture; the Web page's API builds the hosted-pages URL from the request
origin, so the capture removes the e2e port from both sides. The App Store app page was also
checked manually at 1440×1000, **0.0000%**. The
three project settings tabs (`--only settings`, `--only settings-brand`, `--only settings-blocked`
for `/settings/blocked-customers`) report **0.0000%** at both viewports. The other settings tabs
(`settings-audit`, `settings-collaborators`, `settings-verified`, `settings-domains`,
`settings-export`, `settings-ai` and the extra `settings-benchmarks`) are **0.0000–0.0162%** at
1440×1000: the residual is only the `5199` / `8091` port in the URL text the API builds from the
request origin, plus two sub-0.003% glyph-rasterisation flakes. Audit logs and export also pass at
390×844, verified metrics at 0.0304% (same port text) and collaborators at 0.0112%. The Webhooks list
(`--only webhooks`) reports **0.0000%** at both viewports, empty and with a webhook row; the New
webhook form (`--only webhook-new`) and the Edit form (a temporary webhook, captured then deleted)
are **0.0000%** at both viewports; a manual
detail check with a temporary webhook and delivery was **0.0160%** at 1440×1000 (only the “2m ago”
relative time in the Created column) and **0.0000%** at 390×844, and its opened delivery drawer was
**0.0000%** at 1440×1000. The Overview's older sparkline antialiasing difference
(a rounded coordinate in the path) is discounted by the harness (`includeAA: false`) and is
invisible. The Customers table's relative times ("41 min ago") can flip between the two captures
when a run crosses a minute boundary; that is the only source of a larger diff (up to ~0.14% when
eight rows flip together).

Two details explain files that would otherwise look odd:

- `public/design/tokens.css` exists because `app.css` opens with
  `@import "../../../../design/tokens.css"` — four levels up from `apps/dashboard/src/styles/`, but
  one level too many from `apps/dashboard-rust/styles/`. A browser clamps that to
  `/design/tokens.css`, so a copy of the tokens is served there. `styles/index.css` also imports
  `tokens.css` directly.
- `index.html` lists `styles/tokens.css`, `styles/app.css`, `styles/analytics.css`,
  `styles/catalog.css`, `styles/store.css`, `styles/settings.css` and `styles/web.css` with
  `data-trunk rel="copy-file"`: only `styles/index.css` is linked, but the files it imports must
  exist in `dist/`.
- The rust link passes `data-wasm-opt-params="--enable-bulk-memory --enable-bulk-memory-opt
  --enable-nontrapping-float-to-int"`: Rust 1.95 emits those instructions and wasm-opt 131 refuses
  them without the flags, failing `trunk build --release`.
- `styles/account.css` is React's file plus one rule: the tint preview's `.ring` gets the 1px outer
  shadow that Tailwind's `.ring` utility adds in React. Without it the focus-ring preview loses
  its hairline.

## Deliberate gaps (next blocks)

- The first-sale card (`GET /v2/projects/{id}/ai/first_sale`) is not ported. The development project
  has no card, so the Overview matches without it; projects with one will show the gap.
- Every other sidebar item points at its real path, which is not routed yet: the router falls back
  to `/`, i.e. the first project's Overview, exactly as a wrong URL would.
- There is no toast provider yet: actions that React confirms with a toast (audience saved, grant
  made, balance adjusted, offering or product archived) refresh the data without the transient
  message.
- Catalog actions that open a dialog in React are not ported yet: Duplicate/Delete on an offering,
  Edit/Delete on a product or entitlement, the Import products dialog, "Create with AI" (disabled
  with its reason) and the product/offering editors and detail pages. Their buttons keep React's
  markup; New offering/New product "Create from scratch" opens the not-yet-routed editor path and
  falls back to the Overview. Arrows on rows navigate to the (unported) detail routes, which fall
  back the same way.
- No organisation or billing items in the project menu and no account-menu pages.
- Integrations hub: the Intercom inbox partner page lacks the Canvas Kit setup panel and its
  initialize URL; every other catalogue entry uses the generic partner form. Event-name
  placeholders and the paywall "Sent as" hints show the step key instead of each vendor's default
  event name. The partner deliveries table does not poll itself (React refreshes every 2 s while
  pending and every 15 s otherwise); use Refresh. Delivery details show the request cURL, every
  attempt's answer/response body, Retry and Done, but not React's per-attempt request differences or
  the headers table. React's toasts are still missing.
- Scheduled data exports: the run history does not poll itself (React refreshes every 2 s while a
  run is queued or running, and every 20 s otherwise); use Refresh. The Files column lists the keys
  and row counts but has no signed download links; email exports send the links. AWS IAM-role
  credentials are not offered (React does not offer them either). No toasts.
- Attribution: the Cloud plan gate (`PlanSlot`) is not ported, so a paused project shows the
  report's 402 as an error banner rather than the Start Pro panel. Spend is per browser and the CSV
  is built client-side, as in React. No toasts.
- Catalog editors: "Create with AI" stays disabled ("later block"), "Import products" is inert, the
  package grip does not drag (order is the card order), and the offering "New product" button is
  inert. Offering Duplicate creates a copy without its packages. The Product editor renders the
  store/app picker, the Products and Files tabs and the store-price warning, but the CSV download,
  upload, review and commit flow is not ported; its Products tab shows a note instead of the
  checkbox table. The product edit dialog edits name/type/duration but not Test Store prices; the
  product page can refresh App Store/Play prices but cannot change them. There is no plan gate and
  no toast provider.
- Virtual currencies: the list and grants are read from the API and create/edit/archive/delete
  work, but the editor does not add or change product grants. An edit preserves the saved grants;
  change them through the API until the grant picker is ported.
- Benchmarks: peer deciles depend on the nightly Cloud computation; the seeded project has no peer
  group yet, so only the own-numbers state was exercised. The 3 s refetch while the project's own
  numbers are being computed is not ported, and there are no toasts. The opportunity card's "Ask
  FullRevenue AI" starts the conversation and opens it instead of navigating with a pending message.
- Project settings: the write actions are wired but were not exercised in the parity run:
  collaborator roles/invites/removal, Verified Metrics Publish/Save draft/Unpublish and custom
  domain save/verify, domain address/custom-domain save and verify, export creation,
  AI access changes and benchmark sharing. The Export and move tab's Check/Copy data buttons and
  the rest of the move progress/report are not ported (the destination form and command-line help
  render). Audit's From/To fields type dates but have no calendar popover. Verified Metrics'
  project-icon upload button is inert, and its line-chart preview does not load the monthly
  history (the number/sparkline preview does). The Brand tab's font upload, General's
  transfer/delete dialogs and every action above are wired without React's toasts (there is no
  toast provider yet).
- Webhooks: the signing secret is shown only in the create dialog, as in React; there is no rotate
  action (delete and recreate the webhook). The form does not send a test event itself; the detail
  page's Send test event and delivery Retry are wired. The delivery log does not poll itself (React
  refreshes it every 20 s, or every 3 s while a delivery is pending); use the Refresh button. A
  failed Send test event or Retry is silent, for the same missing toast provider.
- Paywalls: the editor's phone is React's captured Trial timeline markup, not a live renderer, so
  editing a text, colour or layout leaves the picture unchanged (the document, tree label and JSON
  do update); the gallery's phone previews are captured markup too. Selecting a template from the
  gallery, the "New paywall" from-scratch dialog, "Generate with AI", the gallery's "Use template"
  dialog and its create call are not ported: their buttons render React's markup and do nothing.
  In the editor, Add, the tree's move/duplicate/remove buttons, layer drag and the keyboard
  shortcuts, Save a version/Duplicate/Delete, Generate with AI, the problems list and the attach
  dialog's own UI are inert (Attach to offering itself is wired). The property panel only edits
  stacks, text, images and the paywall background; the other component types show a note and are
  edited in the JSON tab. Localizations lists React's tab but is a placeholder, and the JSON
  textarea does not write back. Package, locale, dark and intro-offer controls render but do not
  re-render the static preview.
- Targeting: the New audience button and audience conditions are not ported, so the Audiences tab
  is read-only. Rule cards have no drag or arrow-key reordering (the menu's Move up/Move down is
  wired); the AI rule dialog is inert. Experiments: AI draft and enrollment-order drag are not
  ported; the form's Import from targeting and Create/Duplicate offering dialogs are inert, and the
  estimate updates immediately instead of after a 350 ms pause. The detail renders the server's
  guidance, KPIs and metric statistics (intervals, lift, chance to beat the control), but the daily
  chart, CSV exports and platform/country/paywall filters are not ported. No toasts.
- Funnel builder: steps reorder with the arrows, not drag; the Analytics tab, theme editor and the
  publish-problem validation are placeholders (the panel always says ready). The preview is the
  ported renderer, but only the steps and properties listed above are editable. The list's AI draft
  still works; the builder has no AI action. No toasts.
- FullRevenue AI: answers are not painted token by token and Stop/Retry are not wired; the page waits
  for the SSE request to finish and reloads the stored conversation. Resumable streams, the
  Durable Object WebSocket runtime, attachments and `POST …/ai/files`, `@` mentions and
  `GET …/ai/mentions`, the StoreKit viewer, approval submission (Approve/Deny render but are inert)
  and the interrupted-stream Retry banner are not ported. The Conversation list refreshes after
  sends and after rename/delete, but not on a timer. No toasts.
- Ads: AdMob's Connect with Google, Save and connect, Refresh now, Disconnect and the OAuth finish
  handler are inert, so the connected state and the ad unit table are read-only; the Rewards page's
  New rule/Edit rule dialogs, the delete confirmation, Send a test reward (and its dialog) and the
  ledger's Load more and 15 s polling are not ported (toggling, reordering and deleting a rule are
  wired). Apple Search Ads renders its campaign report through
  `/integrations/apple_search_ads`, but React's generic partner page around it (Connection form,
  field validation, Connect) is not ported. No toasts.
- Account settings: two-factor setup calls `POST /auth/2fa/setup` and renders the QR placeholder,
  secret and code field, but "Turn on" (`/auth/2fa/enable`), recovery codes
  (`/auth/2fa/recovery_codes`) and disable (`/auth/2fa/disable`) are inert, and the QR does not
  encode the secret yet. Delete account (`GET/POST /auth/account/delete`) and the Stripe
  Connect action are inert, and the Billing nav entry points at the unported
  `/account/billing` page. Sessions and OAuth token revocation are wired, but the password change
  does not refresh the sessions table. The account's display currency and week start are saved and
  shown on Date and region; other pages' amounts and calendars do not follow them yet. No toasts.
- Billing: the self-hosted page, Owned projects and member tables are browser-validated. The Cloud
  state card, plans, revenue meter, invoices and the Stripe Checkout/Portal redirects are ported
  and compile, but there is no Cloud account or real Stripe session to exercise them here; the
  `?checkout=success|cancelled` return handling, analytics event and 15-second URL cleanup are not
  ported. No toasts.
- New project creates through `POST /v2/projects` and was exercised with a temporary project that
  was deleted afterwards. Receive a project creates a real import token; the move itself
  (`fullrevenue-cli move`) is not executed, the import list does not poll every 3 seconds (reload to
  refresh) and there is no toast. Both entry pages redirect to `/login` when signed out.
- Lifecycle: Customer Center path details, translations, appearance, localization and preview are
  later blocks; only the support settings and the save/reset of the whole document are wired.
  Refund Control's policy preferences, conditions, consent and Save are inert (the page reads the
  current policies and requests). Payment recovery's settings dialog, Turn on and Send due emails
  are inert. Retention's New message dialog, deletion, default/rule submissions and Sync to Apple
  are inert; the Customer Center offers list is read-only. Support's ticket list has no detail
  panel or pagination, and its ticket-detail checkboxes are display-only. Win-back's editor is a
  placeholder. Campaign and test sends render but are inert, and none of these actions shows a
  toast (there is no toast provider yet).
- Web: the funnel builder is a later block: a created funnel opens a placeholder with a link back
  to the list. Stripe Connect/credential saves and checks remain on the app page, which is still a
  read view; the web product dialog is wired but was not exercised against a connected Stripe
  account. Date fields use native date inputs rather than React's calendar popover. Add provider,
  web config, web product, discount and purchase-link actions are wired without React's toasts (no
  toast provider yet).
- Apps and API keys: Add app, API key creation and revocation are wired without React's toasts (no
  toast provider yet), and the revoke confirmation closes before its DELETE answers. The app page
  is a read view: Save changes, Check credentials, Import products, Send a test purchase, Connect
  with Stripe, Apply in Paddle and Delete app keep React's markup but do nothing. It renders the
  full Apple/Google/Amazon credential sections; Stripe, Paddle, Roku and Galaxy show their
  credential status and notifications without the store-specific fields, and the Small Business
  period editor, Galaxy IAP public key, Stripe/Paddle app-user-id matching and "Which purchases
  count" sections are not shown. App ids in the seeded e2e database change when the server restarts,
  so the parity harness resolves `app-detail`'s `{test_app}` to the first Test Store app returned by
  `GET …/apps` (the ids change when the server restarts), and its random test user is normalised for
  the capture.
- Charts: the custom range is read from the URL and sent to the API, but React's two calendar
  `DateField` popovers are not ported, so choosing Custom does not offer date pickers. The Save
  chart dialog, Share preview dialog, chart "Export CSV" menu item and annotation New/Edit/Delete
  dialogs are not ported (the buttons keep React's markup and do nothing); the saved-charts rail
  lists and opens saved charts, but its remove button is inert, and the Annotations tab lists
  annotations without their edit/delete controls. Plot annotations (gold marks on the days) are not
  drawn. A project whose plan requires an upgrade does not show React's "Live data paused" panel.
  The chart page also does not send the account's display currency or week start, so it charts in
  USD with Monday weeks.
- The display currency is USD (React reads the account preference); the theme toggle sets
  `data-theme` but is not saved with `POST /auth/me` and is not restored on reload; sign-up does not
  send `time_zone` (no `Intl` access yet); `?sso_error=` texts and the SSO button are implemented
  but untested because the development server offers no single sign-on.
- Two-factor sign-in is implemented (`POST /auth/login/2fa`) but not exercised: the seeded account
  has it off.
- The account menu does not list organisation settings or Billing (cloud-only surfaces).