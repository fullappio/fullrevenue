+++
title = "How do I import a RevenueCat project with the fullrevenue CLI?"
description = "fullrevenue-cli import copies apps, SDK keys, catalog, customers, subscriptions and purchases from RevenueCat's API v2 into FullRevenue."
template = "doc-migrate.html"
sort_by = "none"

[extra]
section = "migrate"
slug = "importer"
path = "/docs/migrate/importer"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I import a RevenueCat project with the fullrevenue CLI? {#how-do-i-import-a-revenuecat-project-with-the-fullrevenue-cli}

Run `fullrevenue-cli import --from-revenuecat` in a terminal: it asks for a RevenueCat v2 secret key and a FullRevenue secret key, and hides what you type. It reads your RevenueCat project through RevenueCat's REST API v2 and writes it into FullRevenue: apps, public SDK keys, products, entitlements, offerings, packages, customers, aliases, attributes, subscriptions and one-time purchases. It sends no webhooks, resumes where it stopped, and a second run changes nothing that is already right.

**The CLI is `fullrevenue-cli`, built from [`crates/fr-cli`](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-cli)** (`cargo install --path crates/fr-cli`); it is not published to a registry, and its RevenueCat import is still being ported from the TypeScript CLI.

## Run it<a class="h-anchor" href="#run-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#run-it}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-constant)"> --from-revenuecat</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span></span></code></pre></div>

It asks for the two secret keys it needs. Nothing you type or paste is shown, and the keys never go in a command, so they stay out of your shell history:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>RevenueCat secret API key (v2, sk_...):</span></span>&#10;<span class="line"><span>FullRevenue secret API key for the target project:</span></span></code></pre></div>

From source instead (needs pnpm):
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">git</span><span style="color:var(--code-string)"> clone</span><span style="color:var(--code-string)"> https://github.com/fullappio/fullrevenue</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> cd</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> pnpm</span><span style="color:var(--code-string)"> install</span></span>&#10;<span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-constant)"> --filter</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> cli</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-constant)"> --from-revenuecat</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span></span></code></pre></div>

You need:
1. **A RevenueCat secret API key, version 2**, with read access to project configuration (apps, products, entitlements, offerings, packages) and customer information (customers, subscriptions, purchases). A RevenueCat OAuth token (`atk_...`) also works. A public SDK key does not.
2. **Your RevenueCat project id** (`proj...`). It is in the RevenueCat dashboard URL.
3. **A running FullRevenue server and a secret key** (`sk_...`) for the project you import into. Create one on the dashboard's **API keys** page. See [Which key goes where](/docs/concepts/projects-and-apps#which-key-goes-where).

## Commands<a class="h-anchor" href="#commands" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#commands}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Command</th>
<th>What it does</th>
<th>Needs</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>fullrevenue-cli import --from-revenuecat</code></td>
<td>Imports the catalog, then customers page by page</td>
<td><code>--rc-project</code>, <code>--to</code>; asks for both keys</td>
</tr>
<tr>
<td><code>fullrevenue-cli import verify</code></td>
<td>Compares every customer's active entitlements between RevenueCat and FullRevenue</td>
<td><code>--rc-project</code>, <code>--to</code>; asks for both keys</td>
</tr>
<tr>
<td><code>fullrevenue-cli import plan</code></td>
<td>Prints the cutover steps with your app ids and URLs filled in</td>
<td><code>--to</code> (<code>--rc-project</code> optional); asks for the FullRevenue key</td>
</tr>
</tbody>
</table></div>

## Flags<a class="h-anchor" href="#flags" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#flags}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Flag</th>
<th>Meaning</th>
<th>Default</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>--rc-project &lt;id&gt;</code></td>
<td>RevenueCat project id</td>
<td><code>REVENUECAT_PROJECT_ID</code></td>
</tr>
<tr>
<td><code>--to &lt;url&gt;</code></td>
<td>Your FullRevenue server, e.g. <code>http://localhost:8787</code></td>
<td><code>FULLREVENUE_URL</code></td>
</tr>
<tr>
<td><code>--to-project &lt;id&gt;</code></td>
<td>FullRevenue project id</td>
<td>the key's project</td>
</tr>
<tr>
<td><code>--state &lt;file&gt;</code></td>
<td>State file for resuming</td>
<td><code>./fullrevenue-import-&lt;rc project&gt;.json</code></td>
</tr>
<tr>
<td><code>--dry-run</code></td>
<td>Read everything and report what would change; write nothing</td>
<td>off</td>
</tr>
<tr>
<td><code>--restart</code></td>
<td>Ignore the state file and start from the first customer</td>
<td>off</td>
</tr>
<tr>
<td><code>--concurrency &lt;n&gt;</code></td>
<td>Customers fetched in parallel</td>
<td>4</td>
</tr>
<tr>
<td><code>--limit &lt;n&gt;</code></td>
<td>Import only the first n customers, for a trial run</td>
<td>all</td>
</tr>
<tr>
<td><code>--page-size &lt;n&gt;</code></td>
<td>Customers per page and per import call, at most 100</td>
<td>50</td>
</tr>
<tr>
<td><code>--google-tokens &lt;csv&gt;</code></td>
<td>Google Play purchase tokens you already have</td>
<td>none</td>
</tr>
<tr>
<td><code>--no-public-keys</code></td>
<td>Keep FullRevenue's own SDK keys instead of copying RevenueCat's</td>
<td>off (keys are copied)</td>
</tr>
<tr>
<td><code>--emit-events</code></td>
<td>Record lifecycle events and send webhooks for imported purchases</td>
<td>off</td>
</tr>
<tr>
<td><code>--json</code></td>
<td>Print the report as JSON</td>
<td>off</td>
</tr>
<tr>
<td><code>-h</code>, <code>--help</code></td>
<td>Show help</td>
<td></td>
</tr>
</tbody>
</table></div>

One more flag exists for testing and is not in `--help`: `--rc-url <url>` (RevenueCat's API base, default `https://api.revenuecat.com`). `--from-revenuecat` names the source; it is accepted but not required.

**A page that times out.** The CLI waits 60 seconds for each import call and tries a page that timed out once more. If it times out again, the import stops with a message such as `Run the same command again with --page-size 25: it resumes at this page.` Run that command: the state file keeps every page already imported, and pages are idempotent. Versions before 0.3.0 read pages of 100 and retried a timed-out page five times.

**Keys.** In a terminal, the CLI asks for each missing key with hidden input. It accepts a RevenueCat secret key (`sk_...`) or OAuth token (`atk_...`) and asks again when you paste a public SDK key. Without a terminal (CI, piped input), nothing can be typed, so set the keys from your secret store:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>Key</th>
<th>Flag (also works)</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>REVENUECAT_API_KEY</code></td>
<td>RevenueCat secret key, v2 (<code>sk_...</code>) or OAuth token (<code>atk_...</code>)</td>
<td><code>--rc-key &lt;key&gt;</code></td>
</tr>
<tr>
<td><code>FULLREVENUE_API_KEY</code></td>
<td>FullRevenue secret key of the target project</td>
<td><code>--to-key &lt;key&gt;</code></td>
</tr>
</tbody>
</table></div>

A key passed as `--rc-key` or `--to-key` stays in your shell history, so prefer the prompt or the variable. A flag wins over its variable, and either one skips the prompt. `REVENUECAT_PROJECT_ID` and `FULLREVENUE_URL` work the same way for `--rc-project` and `--to`.

**Exit codes:** `0` success; `1` failure, or differences found by `import verify`; `2` wrong usage, such as a missing flag, a missing key without a terminal, or a public key passed as `--rc-key`; `130` cancelled with Ctrl+C at a key prompt.

Source: [`packages/importer/src/cli.ts`](https://github.com/fullappio/fullrevenue/blob/main/packages/importer/src/cli.ts).

## Start with a dry run<a class="h-anchor" href="#start-with-a-dry-run" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#start-with-a-dry-run}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-constant)"> --from-revenuecat</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> http://localhost:8787</span><span style="color:var(--code-constant)"> --dry-run</span></span></code></pre></div><p>A dry run reads the whole RevenueCat project and prints what it would create. It writes nothing to FullRevenue and does not save a state file. Add <code>--limit 50</code> to try the real import on 50 customers first.</p>

## Stop and resume at any time<a class="h-anchor" href="#stop-and-resume-at-any-time" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#stop-and-resume-at-any-time}
- Progress shows on one line on stderr. The report goes to stdout.
- The state file (`fullrevenue-import-<rc project>.json` by default) records the catalog mapping, the last customer page that finished, the counts and the problems found.
- If the run stops (network error, Ctrl-C, a closed laptop), run the same command again. It continues after the last finished page.
- When a pass has finished, running the command again starts a new full pass. The catalog is always re-synced. Because the import is idempotent, this is how you keep FullRevenue current during the [dual run](/docs/migrate/dual-run); a daily run is safe.
- A state file belongs to one RevenueCat project and one FullRevenue project. Use `--state` with another file, or `--restart`, to import somewhere else.

**Speed:** about 5 requests per customer. RevenueCat allows 480 requests a minute ([rate limits](https://www.revenuecat.com/docs/api-v2)), so expect about 90 customers a minute (100,000 customers take about 18 hours). On a 429 the importer waits for `Retry-After`, and it retries 5xx answers.

## Read the report<a class="h-anchor" href="#read-the-report" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#read-the-report}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>Import finished: RevenueCat project proj1ab2c3d4 -> https://fullrevenue.example.com (project projujvzn2wl).</span></span>&#10;<span class="line"><span></span></span>&#10;<span class="line"><span>Catalog</span></span>&#10;<span class="line"><span>  Apps           2 created, 0 already there</span></span>&#10;<span class="line"><span>  Products       6 created, 0 already there</span></span>&#10;<span class="line"><span>  Entitlements   1 created, 0 already there</span></span>&#10;<span class="line"><span>  Offerings      2 created, 0 already there</span></span>&#10;<span class="line"><span>  Packages       4 created, 0 already there</span></span>&#10;<span class="line"><span>  SDK keys       2 kept (existing app builds keep working with FullRevenue)</span></span>&#10;<span class="line"><span></span></span>&#10;<span class="line"><span>Customers (pass 1, complete)</span></span>&#10;<span class="line"><span>  1200 customers imported (1180 new, 20 merged with existing ones)</span></span>&#10;<span class="line"><span>  950 subscriptions, 130 one-time purchases</span></span>&#10;<span class="line"><span>  310 Google Play subscriptions need a purchase token (add the service account and run again; see "fullrevenue-cli import plan")</span></span>&#10;<span class="line"><span></span></span>&#10;<span class="line"><span>Store credentials to re-enter in FullRevenue (they cannot be exported)</span></span>&#10;<span class="line"><span>  - ...</span></span></code></pre></div><p>The problem sections are <strong>Store credentials to re-enter</strong>, <strong>Skipped</strong>, <strong>Errors</strong> and <strong>Notes</strong>. Each shows 50 lines; the full list is in the state file. <code>--json</code> prints everything.</p>

After the first import, enter each app's store credentials in the dashboard (**Apps** → your app) and **run the import again**. With the credentials in place, FullRevenue:
- confirms each App Store subscription's `original_transaction_id` with Apple, and
- looks up each Google Play subscription's purchase token from its order id.

That is how FullRevenue recognises the imported subscription when the store or the app reports on it later, instead of creating a second one. See [Connect the App Store](/docs/guides/app-store) and [Connect Google Play](/docs/guides/google-play).

## Check the result with import verify<a class="h-anchor" href="#check-the-result-with-import-verify" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#check-the-result-with-import-verify}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-string)"> verify</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span></span></code></pre></div><p>For every customer it compares the active entitlements (by identifier), their expiry dates, and how many subscriptions give access. It prints totals for customers, active subscriptions and active entitlements on both sides, then each difference, and exits with <code>1</code> when there is one. Purchases made since the last import show up as differences: run the import again, then verify again. <code>--limit</code> and <code>--concurrency</code> work here too.</p>

## Print the cutover plan<a class="h-anchor" href="#print-the-cutover-plan" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#print-the-cutover-plan}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-string)"> plan</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span></span></code></pre></div><p>It asks only for the FullRevenue key, then prints numbered steps for your project: import status, which apps still need store credentials, the notification URL of each app and the forwarding call, the SDK change, the daily re-import, and the final cutover. The same steps are in the <a href="/docs/migrate/cutover-checklist">cutover checklist</a>.</p>

## Google Play purchase tokens<a class="h-anchor" href="#google-play-purchase-tokens" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-play-purchase-tokens}
RevenueCat's [API v2](https://www.revenuecat.com/docs/api-v2) gives Google Play order ids, not purchase tokens, and Google's API needs the token. FullRevenue gets tokens in four ways:
1. **Your service account.** After you add it to the app, the next import looks up tokens by order id with Google's orders API.
2. **A CSV file** you pass with `--google-tokens tokens.csv`, for example an export from RevenueCat support.
3. **Google's next renewal notification** for that subscription, which carries the token.
4. **The app's `syncPurchases()`** call, once after the update.

Until a subscription has its token, its key is `needs_token_refresh:<order id>` and the customer **keeps access**. A later import with the token upgrades the row in place.

The CSV needs a header row. Columns are matched by name, case-insensitive, and separated by commas, semicolons or tabs:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Meaning</th>
<th>Accepted column names</th>
</tr>
</thead>
<tbody>
<tr>
<td>Purchase token (required)</td>
<td><code>purchase_token</code>, <code>token</code>, <code>fetch_token</code></td>
</tr>
<tr>
<td>Order id</td>
<td><code>order_id</code>, <code>orderid</code>, <code>store_transaction_id</code>, <code>store_subscription_identifier</code></td>
</tr>
<tr>
<td>App user id</td>
<td><code>app_user_id</code>, <code>rc_original_app_user_id</code>, <code>customer_id</code></td>
</tr>
<tr>
<td>Product id</td>
<td><code>product_id</code>, <code>product_identifier</code></td>
</tr>
</tbody>
</table></div>

Each row needs the token plus either an order id, or an app user id and a product id. Renewal order ids like `GPA.1234-5678-9012-34567..0` also match their base order id.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">CSV</span><button type="button" class="copy" aria-label="Copy CSV code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="csv"><code><span class="line"><span style="color:var(--code-fg)">purchase_token,</span><span style="color:var(--code-keyword)">order_id</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">abcdefghijk.AO-J1Oz...,</span><span style="color:var(--code-keyword)">GPA.3312-8841-2231-55120</span></span></code></pre></div>

## The server endpoints it calls<a class="h-anchor" href="#the-server-endpoints-it-calls" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-server-endpoints-it-calls}
The importer writes through three FullRevenue endpoints. They are FullRevenue extensions, not part of RevenueCat's API. You can call them yourself, for example to import from your own database. All take a secret key.

**`POST /v2/projects/{project_id}/import/customers`** takes up to 100 customers per call. It needs the `customer_information:customers:read_write` permission.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/import/customers</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{</span></span>&#10;<span class="line"><span style="color:var(--code-string)">  "customers": [{</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "id": "user_123",</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "aliases": ["$RCAnonymousID:0f3c9a..."],</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "first_seen_at": 1719830400000,</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "attributes": [{ "name": "$email", "value": "a@example.com", "updated_at": 1719830400000 }],</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "subscriptions": [{</span></span>&#10;<span class="line"><span style="color:var(--code-string)">      "app_id": "app1a2b3c4d", "store": "app_store", "product_identifier": "pro_monthly", "environment": "production",</span></span>&#10;<span class="line"><span style="color:var(--code-string)">      "starts_at": 1719830400000, "current_period_starts_at": 1725105600000, "current_period_ends_at": 1727784000000,</span></span>&#10;<span class="line"><span style="color:var(--code-string)">      "status": "active", "auto_renewal_status": "will_renew",</span></span>&#10;<span class="line"><span style="color:var(--code-string)">      "store_subscription_identifier": "2000000712345678", "original_transaction_id": "2000000612345678"</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    }],</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "purchases": [{</span></span>&#10;<span class="line"><span style="color:var(--code-string)">      "app_id": "app1a2b3c4d", "store": "app_store", "product_identifier": "lifetime",</span></span>&#10;<span class="line"><span style="color:var(--code-string)">      "purchased_at": 1719830400000, "store_purchase_identifier": "2000000512345678", "status": "owned"</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    }]</span></span>&#10;<span class="line"><span style="color:var(--code-string)">  }]</span></span>&#10;<span class="line"><span style="color:var(--code-string)">}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">import_result</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">emit_events</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">false</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">customers</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">user_123</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">status</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">created</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">subscriptions</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">purchases</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">needs_token_refresh</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">0</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">notes</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[]}]}</span></span></code></pre></div><ul> <li>Dates are milliseconds since 1970.</li> <li>Subscriptions are keyed the way the stores report them: App Store by <code>original_transaction_id</code>, Google Play by <code>purchase_token</code> (send it when you have it), others by <code>store_subscription_identifier</code>.</li> <li><code>emit_events</code> (default <code>false</code>): <code>true</code> records lifecycle events and queues webhooks as if the purchases just happened.</li> <li><code>resolve_store_ids</code> (default <code>true</code>): use the app's store credentials, when set, to confirm Apple original transaction ids and look up Google purchase tokens.</li> <li>Each customer's <code>status</code> is <code>created</code>, <code>updated</code> or <code>merged</code>. Customers that share an alias with an existing customer merge into one.</li> <li>Subscriptions that already ended import as expired, so the expiration job sends nothing for old history.</li> </ul>

**`POST /v2/projects/{project_id}/import/apps/{app_id}/public_key`** sets an app's public SDK key to the key your shipped builds use. It needs `project_configuration:apps:read_write`. The key must start with the app type's prefix (for example `appl_` for `app_store`, `goog_` for `play_store`), and no other app may use it.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/import/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID</span><span style="color:var(--code-string)">/public_key</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"public_key":"appl_AbCdEfGhIjKlMnOp"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">public_api_key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pk_app1a2b3c4d</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">appl_AbCdEfGhIjKlMnOp</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">environment</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">production</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">app1a2b3c4d</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790798214712</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>

**`GET /v2/projects/{project_id}/import/status`** counts what is in the project and how many Google Play subscriptions still wait for a purchase token. It needs `customer_information:customers:read`.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/import/status</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">import_status</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">customers</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1200</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">subscriptions</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">950</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">needs_token_refresh</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">310</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">needs_token_refresh_by_app</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app9l7z3oij</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">310</span><span style="color:var(--code-punct)">}}</span></span></code></pre></div><p>The full reference is in <a href="/docs/api/extensions">REST API extensions</a>.</p>

## Use it from code<a class="h-anchor" href="#use-it-from-code" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-it-from-code}
The package exports `runImport`, `formatReport`, `verifyImport` and `buildPlan`:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="ts"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> formatReport</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> runImport </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">fullrevenue</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> report </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-function)"> runImport</span><span style="color:var(--code-punct)">({</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  rcKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">env</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">REVENUECAT_API_KEY</span><span style="color:var(--code-punct)">!,</span><span style="color:var(--code-property)"> rcProject</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">proj1ab2c3d4</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  to</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">http://localhost:8787</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-property)"> toKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">env</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">FULLREVENUE_API_KEY</span><span style="color:var(--code-punct)">!,</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  statePath</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">./import-state.json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">});</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">console</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">log</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">formatReport</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">report</span><span style="color:var(--code-punct)">));</span></span></code></pre></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Migrate from RevenueCat](/docs/migrate)
- [Dual run](/docs/migrate/dual-run)
- [Cutover checklist](/docs/migrate/cutover-checklist)
- [REST API v2](/docs/api/rest-v2)
- [Authentication](/docs/api/authentication)
