+++
title = "What is FullRevenue? | FullRevenue Docs"
description = "FullRevenue is an open-source backend for in-app purchases and subscriptions on the App Store, Google Play, Amazon, Stripe and the web."
template = "docs-index.html"
sort_by = "none"

[extra]
section = "getting-started"
path = "/docs/getting-started"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What is FullRevenue? {#what-is-fullrevenue}

FullRevenue is an open-source backend for in-app purchases and subscriptions on the App Store, Google Play, Amazon, Stripe and the web. You install the FullRevenue SDK in your app. FullRevenue then checks every purchase with the store, keeps each customer's access in sync and tells your backend what happened. The quickest start is **FullRevenue Cloud**: [start for free](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// iOS: install the FullRevenue SDK, then pass your app's key. On FullRevenue Cloud that is all the setup.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> RevenueCat</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span></code></pre></div>

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account. The install line for every platform is in [Which SDKs does FullRevenue have?](/docs/sdks).

<span class="shot stream doc-video"><iframe src="https://customer-fmxk2rh71xv35llp.cloudflarestream.com/2c1ee96b760bade2f41b145246e5a4d7/iframe?poster=https%3A%2F%2Fup.vocostar.com%2Fvideos%2Ffullrevenue-platform-demo.webp&preload=metadata" title="2½-minute demo of the FullRevenue platform: switch from RevenueCat in one line, import and verify, then the dashboard, enterprise controls, self-hosting and pricing" loading="lazy" allow="accelerometer; gyroscope; autoplay; encrypted-media; picture-in-picture; fullscreen" allowfullscreen></iframe></span>

*Watch the 2:32 walkthrough, or [on YouTube](https://www.youtube.com/watch?v=iZH8eTC5B1c). [Watch page](https://up.vocostar.com/watch/fullrevenue-platform-demo).*

> Every page states what exists today and what is planned. Current limits are listed in [Known issues](/docs/help/known-issues).

## FullRevenue checks purchases, keeps access in sync and runs your paywalls<a class="h-anchor" href="#fullrevenue-checks-purchases-keeps-access-in-sync-and-runs-your-paywalls" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#fullrevenue-checks-purchases-keeps-access-in-sync-and-runs-your-paywalls}
- **It checks every purchase with the store.** App Store purchases are verified against Apple's signed transactions and the App Store Server API. Google Play purchases are verified with the Google Play Developer API. Nothing is trusted from the device alone.
- **It keeps each customer's access up to date.** It turns store events (renewals, cancellations, billing problems, refunds, pauses) into **entitlements**. An entitlement is the access your app checks, such as `pro`.
- **It serves your paywall's contents.** An **offering** is the set of products your paywall shows, grouped into **packages**. You build [paywalls](/docs/guides/paywalls) from templates in a visual editor and compare them with [experiments](/docs/guides/experiments).
- **It tells your backend what happened.** [Webhooks](/docs/guides/webhooks) carry an HMAC signature, and [integrations](/docs/guides/integrations) send the same events to analytics and marketing tools.
- **It shows your numbers.** [Charts](/docs/guides/charts) cover revenue, subscribers, trials and churn.
- **It sells beyond the app stores.** [Web checkout](/docs/guides/web-billing) runs on your own Stripe account, and in-app currencies let you sell credits.
- **It gives you APIs and a dashboard.** REST APIs (v1 and v2) and a web dashboard manage the catalog, customers, apps, API keys and webhooks.

## FullRevenue is open source, and Cloud Pro is free until your apps make $10,000 a month<a class="h-anchor" href="#fullrevenue-is-open-source-and-cloud-pro-is-free-until-your-apps-make-10000-a-month" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#fullrevenue-is-open-source-and-cloud-pro-is-free-until-your-apps-make-10000-a-month}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>FullRevenue</th>
</tr>
</thead>
<tbody>
<tr>
<td>Source code</td>
<td>Open source: the server and dashboard are AGPL-3.0 (<a href="https://github.com/fullappio/fullrevenue">repository</a>), and the SDKs are MIT</td>
</tr>
<tr>
<td>Where it runs</td>
<td>FullRevenue Cloud at <code>https://up.vocostar.com</code></td>
</tr>
<tr>
<td>Price</td>
<td>FullRevenue Cloud Pro is free until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month; Enterprise is custom. See <a href="/docs/guides/cloud-billing">Cloud billing</a></td>
</tr>
<tr>
<td>App changes</td>
<td>Install the FullRevenue SDK and pass your app's key.</td>
</tr>
<tr>
<td>Data</td>
<td>FullRevenue runs the database for you</td>
</tr>
</tbody>
</table></div>

## Your app talks to FullRevenue, and FullRevenue talks to the stores<a class="h-anchor" href="#your-app-talks-to-fullrevenue-and-fullrevenue-talks-to-the-stores" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#your-app-talks-to-fullrevenue-and-fullrevenue-talks-to-the-stores}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span> Your app (FullRevenue SDK)</span></span>&#10;<span class="line"><span>      │  GET /v1/subscribers/{id}, GET .../offerings, POST /v1/receipts</span></span>&#10;<span class="line"><span>      ▼</span></span>&#10;<span class="line"><span> FullRevenue server ◀──── App Store Server Notifications v2, Google Play real-time notifications</span></span>&#10;<span class="line"><span>      │  Postgres (customers, purchases, events)</span></span>&#10;<span class="line"><span>      ├──▶ Webhooks to your backend (INITIAL_PURCHASE, RENEWAL, EXPIRATION ...)</span></span>&#10;<span class="line"><span>      └──▶ Dashboard and REST API (catalog, customers, keys)</span></span></code></pre></div>

1. The app asks FullRevenue for offerings and customer info.
2. The user buys through the App Store, Google Play or the built-in **Test Store**. The Test Store lets you buy before you have an App Store or Google Play account.
3. The SDK posts the purchase to `POST /v1/receipts`. FullRevenue verifies it with the store and answers with updated customer info, including active entitlements.
4. Later changes, such as renewals and refunds, arrive as store notifications. FullRevenue updates the customer and sends webhooks.

## Switching from RevenueCat? Keep your SDK and change one line<a class="h-anchor" href="#switching-from-revenuecat-keep-your-sdk-and-change-one-line" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#switching-from-revenuecat-keep-your-sdk-and-change-one-line}
An app that already ships the RevenueCat SDK can keep it. Set the SDK's proxy URL to FullRevenue before `configure`, turn off its response-signature check, and keep your purchase code. FullRevenue implements the API that the RevenueCat SDKs call, its REST APIs are RevenueCat-compatible, and its webhooks use RevenueCat's payload shape.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Switching from RevenueCat: keep the RevenueCat SDK and point it at FullRevenue Cloud, or at your own server.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">string</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)!</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Configuration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">entitlementVerificationMode</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .disabled</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-punct)">())</span></span></code></pre></div>

The full order of steps, with the importer and a side-by-side run, is in [Migrate from RevenueCat](/docs/migrate).

FullRevenue is not affiliated with, endorsed by or sponsored by RevenueCat, Inc. "RevenueCat" is a trademark of RevenueCat, Inc. and is used here only to describe compatibility.

## Where to go next<a class="h-anchor" href="#where-to-go-next" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-to-go-next}
- **Try it in 5 minutes:** [create a free FullRevenue Cloud account](https://up.vocostar.com/signup), then follow the [Quickstart](/docs/getting-started/quickstart).
- **Install the SDK for your platform:** [SDK guides](/docs/sdks).
- **Learn the model:** [Concepts](/docs/concepts).
- **Already selling with your own StoreKit or Google Play Billing code?** [Import your products](/docs/guides/import-products) from App Store Connect, Google Play or Stripe, install the FullRevenue SDK, and call `syncPurchases()` once so current subscribers keep access. See [How do I connect my app?](/docs/getting-started/connect-your-app).
- **Switching from RevenueCat? Keep your SDK and change one line:** [Migrate from RevenueCat](/docs/migrate).
- **Run your own server (advanced):** [Self-hosting](/docs/guides/self-hosting) and [Going to production](/docs/guides/going-to-production).
- **Look something up:** [API reference](/docs/api), [Help center](/docs/help), [Blog](/blog).
