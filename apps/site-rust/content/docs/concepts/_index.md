+++
title = "How is FullRevenue organized? | FullRevenue Docs"
description = "A server holds projects. A project holds apps (one per store), a catalog of products, entitlements, offerings and packages, and customers with their purchases and events."
template = "docs-index.html"
sort_by = "none"

[extra]
section = "concepts"
path = "/docs/concepts"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How is FullRevenue organized? {#how-is-fullrevenue-organized}

A FullRevenue server holds **projects**. A project holds **apps** (one per store), a **catalog** (products, entitlements, offerings, packages) and **customers** (with their subscriptions, one-time purchases and events). Your app checks **entitlements**, not products.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>Project "Scanner"</span></span>&#10;<span class="line"><span>├── Apps            App Store app (appl_ key) · Google Play app (goog_ key) · Test Store app (test_ key)</span></span>&#10;<span class="line"><span>├── Products        pro_monthly (App Store) · pro:monthly (Google Play) · pro_monthly (Test Store) · lifetime</span></span>&#10;<span class="line"><span>├── Entitlements    pro  ← unlocked by any of the products above</span></span>&#10;<span class="line"><span>├── Offerings       default (current)  →  packages $rc_monthly, $rc_annual  →  one product per app</span></span>&#10;<span class="line"><span>└── Customers       user_42 (aliases: $RCAnonymousID:ab12…, user_42)</span></span>&#10;<span class="line"><span>                      ├── subscriptions and one-time purchases, per store</span></span>&#10;<span class="line"><span>                      └── events: INITIAL_PURCHASE, RENEWAL, CANCELLATION, EXPIRATION …</span></span></code></pre></div>

## The pages in this section<a class="h-anchor" href="#the-pages-in-this-section" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-pages-in-this-section}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Page</th>
<th>What it explains</th>
</tr>
</thead>
<tbody>
<tr>
<td><a href="/docs/concepts/projects-and-apps">Projects, apps and API keys</a></td>
<td>What a project is, which app types exist, and which key goes where</td>
</tr>
<tr>
<td><a href="/docs/concepts/products-and-entitlements">Products and entitlements</a></td>
<td>How store products map to the access your app checks</td>
</tr>
<tr>
<td><a href="/docs/concepts/offerings-and-packages">Offerings and packages</a></td>
<td>How the paywall's contents are chosen without an app update</td>
</tr>
<tr>
<td><a href="/docs/concepts/customers-and-app-user-ids">Customers and app user IDs</a></td>
<td>Anonymous IDs, <code>logIn</code>, aliases, and who owns a restored purchase</td>
</tr>
<tr>
<td><a href="/docs/concepts/subscriptions-and-events">Subscriptions and events</a></td>
<td>Lifecycle states, grace periods, refunds, and the events each change produces</td>
</tr>
<tr>
<td><a href="/docs/concepts/sandbox">Sandbox and production</a></td>
<td>How test purchases are kept apart from real ones</td>
</tr>
</tbody>
</table></div>

## Words used across the docs<a class="h-anchor" href="#words-used-across-the-docs" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#words-used-across-the-docs}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Word</th>
<th>Meaning</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>FullRevenue SDK</strong></td>
<td>The SDK your app installs for its platform. It calls FullRevenue Cloud by default. See <a href="/docs/sdks">SDK guides</a></td>
</tr>
<tr>
<td><strong>Proxy URL</strong></td>
<td>The SDK setting that names the server the SDK calls. You set it when you self-host, or when you switch an app that ships the RevenueCat SDK to FullRevenue</td>
</tr>
<tr>
<td><strong>Public app key</strong></td>
<td>A per-app key the SDK sends (<code>appl_</code>, <code>goog_</code>, <code>test_</code> …). Safe to ship in an app</td>
</tr>
<tr>
<td><strong>Secret key</strong></td>
<td>A per-project key (<code>sk_…</code>) for the REST API and your backend. Never ship it in an app</td>
</tr>
<tr>
<td><strong>App user ID</strong></td>
<td>The ID the SDK uses for the current user: either your own ID or an anonymous <code>$RCAnonymousID:…</code></td>
</tr>
<tr>
<td><strong>Customer info</strong></td>
<td>The JSON the SDK decodes into <code>CustomerInfo</code>: entitlements, subscriptions and one-time purchases</td>
</tr>
<tr>
<td><strong>Test Store</strong></td>
<td>FullRevenue's built-in store for development. Purchases need no App Store or Google Play account and are always sandbox</td>
</tr>
<tr>
<td><strong>Sandbox</strong></td>
<td>Test purchases (App Store sandbox, Google Play test purchases, the Test Store). They are kept apart from production in metrics and can be filtered for webhooks. See <a href="/docs/concepts/sandbox">Sandbox and production</a></td>
</tr>
</tbody>
</table></div>
