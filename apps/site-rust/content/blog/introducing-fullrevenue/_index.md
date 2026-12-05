+++
title = "Introducing FullRevenue, an open-source backend for in-app purchases"
description = "FullRevenue is an open-source backend for in-app purchases that works with the RevenueCat SDK, free to start on FullRevenue Cloud."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "introducing-fullrevenue"
path = "/blog/introducing-fullrevenue"
active_nav = "/blog"
og_type = "article"
image = "og/blog/introducing-fullrevenue.png"
image_width = 1200
image_height = 630
image_alt = "Introducing FullRevenue, an open-source backend for in-app purchases"
modified = "2026-11-23"
+++


# Introducing FullRevenue, an open-source backend for in-app purchases {#introducing-fullrevenue-an-open-source-backend-for-in-app-purchases}

FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions, free to start on [FullRevenue Cloud](https://up.vocostar.com/signup). It speaks the same API as RevenueCat's backend, so an app that already uses the RevenueCat SDK can talk to FullRevenue by changing one setting: the SDK's proxy URL. Your purchase code, your offerings and your customers stay where they are.

**Update, 2026-10-02: the FullRevenue SDK is published for every platform.** New apps install it and pass their app's key. On FullRevenue Cloud nothing else is needed. [Which SDKs does FullRevenue have?](/docs/sdks) lists the install line for each platform. The rest of this post describes FullRevenue on launch day.

This post says what we built, why, and exactly what it does today.

## Why we built it<a class="h-anchor" href="#why-we-built-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-we-built-it}
Subscription apps need a backend that checks store receipts, tracks who has access, follows renewals and refunds, and tells the app's own server what happened. RevenueCat made that easy, and its SDKs are some of the best-maintained open-source code in mobile. We wanted three things that a hosted service cannot give.

**No share of revenue.** RevenueCat's Pro plan is free up to $2,500 in monthly tracked revenue, then charges 1% of tracked revenue ([RevenueCat pricing](https://www.revenuecat.com/pricing)). At $50,000 a month that is roughly $500 a month. At $500,000 a month it is roughly $5,000 a month, or $60,000 a year. FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month.

**Your own data, in your own region.** Purchases, customers, receipts and events live in your Postgres database. You choose where it runs, who can read it and how long it keeps things. Nothing leaves your infrastructure unless you send it.

**Code you can read.** The server decides who gets access to your paid features. With FullRevenue you can read that code, test it and change it.

## How it works<a class="h-anchor" href="#how-it-works" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-it-works}
One server process serves four things on one port:
- the **SDK API** under `/v1`, the endpoints the RevenueCat SDKs call;
- the **REST API** under `/v2`, for your backend and scripts;
- **store notifications** from Apple and Google, under `/v1/notifications/...`;
- the **dashboard**, at `/login`.

The app changes one line. On iOS:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Point the SDK at your FullRevenue server; nothing else in the app changes.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">string</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://fullrevenue.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)!</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span></code></pre></div>

Every other RevenueCat SDK has the same setting, from React Native's `setProxyURL` to the `httpConfig.proxyURL` option in purchases-js. When the SDK posts a purchase, FullRevenue verifies it with Apple or Google, stores it, answers with the customer's entitlements, and sends a webhook to your backend. The webhook has the same JSON shape and the same kind of signature header as RevenueCat's, so an existing handler keeps working.

A real answer from a local server, after a Test Store purchase, starts like this:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">request_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-09-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">subscriber</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">entitlements</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-property)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">expires_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-10-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">product_identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">purchase_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-09-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">grace_period_expires_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">original_app_user_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">user_1</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">purchased_products</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">should_consume</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)"> }</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

## What works today<a class="h-anchor" href="#what-works-today" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-works-today}
- **The SDK endpoints**: customer info, offerings, receipts, `logIn`, attributes, the product-to-entitlement mapping for offline entitlements, and the configuration and event endpoints the SDKs call on start.
- **Four stores for receipts**: App Store, Mac App Store, Google Play and our own Test Store. StoreKit 2 signed transactions are verified against Apple's certificate chain. Google purchases are read from the Play Developer API and acknowledged.
- **Store notifications**: App Store Server Notifications v2 and Google Play real-time notifications, with a setup-health check that tells you whether they arrive.
- **Identity**: anonymous IDs, `logIn`, aliases, and the four restore rules (`transfer`, `transfer_if_no_active`, `keep`, `share`).
- **Webhooks**: fifteen event types, HMAC signatures, an `Authorization` header you choose, and retries after 5, 10, 20, 40 and 80 minutes.
- **REST API v1 and the core of v2**: customers, subscriptions, purchases, entitlements, offerings, packages, products, apps and projects.
- **A dashboard** with overview metrics, customers, catalog, webhooks, API keys and setup health.
- **Response signing** in the same format the SDKs verify.
- **An importer** that copies a RevenueCat project's catalog, customers and public app keys. It runs from source today.
- **MIT forks of all ten RevenueCat SDKs**, patched and checked. They were published on 2026-10-02 as the FullRevenue SDK.

## What does not work yet<a class="h-anchor" href="#what-does-not-work-yet" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-not-work-yet}
We would rather you hear this from us than find out in production.
- **No real App Store or Google Play sandbox purchase has run end to end.** The store code is tested against mocked Apple and Google APIs only.
- **Paywalls, experiments, targeting, Customer Center and virtual currencies** are not built. The SDK hides them instead of crashing.
- **Amazon, Stripe, Web Billing, Paddle and Roku** receipts are refused.
- **With the stock SDK, response signatures read as FAILED**, because we cannot sign with RevenueCat's key. You turn the check off, or build our forks with your own key.
- **The SDK forks ran from source on launch day.** They were published on 2026-10-02 on CocoaPods, Swift Package Manager, Maven Central, npm, OpenUPM and git tags ([SDK guides](/docs/sdks)). The importer CLI (`fullrevenue-cli`) and the MCP server (`fullrevenue-mcp`) build from the repository; no hosted MCP server is deployed.

The full list, with a workaround for each item, is in [Known issues](/docs/help/known-issues).

## How to try it<a class="h-anchor" href="#how-to-try-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-to-try-it}
The fastest way is FullRevenue Cloud: [start for free](https://up.vocostar.com/signup) (Pro costs $0 until your apps make $10,000 a month), then install the FullRevenue SDK for your platform and pass your app's key ([SDK guides](/docs/sdks)). An app that already ships the RevenueCat SDK can instead point its proxy URL at `https://up.vocostar.com`.

The [quickstart](/docs/getting-started/quickstart) walks through each step.

If you already use RevenueCat, read [Migrate from RevenueCat](/docs/migrate) before you touch production. The order of steps matters.

## What comes next<a class="h-anchor" href="#what-comes-next" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-comes-next}
Our next milestones, in order:
1. Real App Store and Google Play sandbox purchases, end to end.
2. Published SDK forks, a published importer and a published MCP package. The SDK forks were published on 2026-10-02.

FullRevenue Cloud is already live, with [open sign-up](https://up.vocostar.com/signup), and the native iOS and Android SDKs load and buy Test Store products.

The build plan is public in the repository. FullRevenue is not affiliated with RevenueCat. "RevenueCat" is a trademark of RevenueCat, Inc., and we use it only to describe compatibility.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
