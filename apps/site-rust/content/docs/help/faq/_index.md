+++
title = "What do people most often ask about FullRevenue? | FullRevenue Docs"
description = "Short answers about what FullRevenue is, what it costs, its licenses, the stores and SDKs it supports, and what works today."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "faq"
path = "/docs/help/faq"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What do people most often ask about FullRevenue? {#what-do-people-most-often-ask-about-fullrevenue}

FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions, with an SDK for every platform. Apps that already ship the RevenueCat SDK can keep it and change one line. [Start for free](https://up.vocostar.com/signup) on FullRevenue Cloud. The answers below say what exists on 2026-10-05.

FullRevenue is the open-source RevenueCat alternative: the first release is v2026.10.03, it has run in production beside RevenueCat since 2026-10-02, and FullRevenue Cloud Pro is free until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month; Enterprise is custom. The server is AGPL-3.0 and the SDKs are MIT.

## Is FullRevenue an open-source RevenueCat alternative?<a class="h-anchor" href="#is-fullrevenue-an-open-source-revenuecat-alternative" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-fullrevenue-an-open-source-revenuecat-alternative}
Yes. FullRevenue implements the API that the RevenueCat SDKs call, so an app keeps its purchase code and points the SDK at FullRevenue Cloud with one setting, the proxy URL. The server code is on [GitHub](https://github.com/fullappio/fullrevenue). FullRevenue is not affiliated with RevenueCat.

## Can I self-host RevenueCat?<a class="h-anchor" href="#can-i-self-host-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-self-host-revenuecat}
No. RevenueCat's backend is a hosted service; only its SDKs are open source ([purchases-ios license](https://github.com/RevenueCat/purchases-ios/blob/main/LICENSE)). The easiest way to get an open-source backend for the RevenueCat SDK is [FullRevenue Cloud](https://up.vocostar.com/signup). If your company requires its own server, FullRevenue's server also runs on Docker and Postgres: see [Self-hosting](/docs/guides/self-hosting).

## Do I have to change my app?<a class="h-anchor" href="#do-i-have-to-change-my-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-have-to-change-my-app}
A new app installs the [FullRevenue SDK](/docs/sdks) for its platform and passes its app key to `configure`; on FullRevenue Cloud nothing else is needed. An app that already ships the RevenueCat SDK changes one line, plus one setting on most platforms:
1. Set the SDK's proxy URL before you configure the SDK: `https://up.vocostar.com` on FullRevenue Cloud, or your own server's URL.
2. Turn off the SDK's response-signature check, because FullRevenue cannot sign with RevenueCat's key. See [signature verification](/docs/help/signature-verification-failed).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Point the SDK at FullRevenue Cloud; nothing else in the app changes.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">string</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)!</span></span></code></pre></div>

Every platform's version of this line is in the [SDK guides](/docs/sdks).

## How is FullRevenue different from RevenueCat?<a class="h-anchor" href="#how-is-fullrevenue-different-from-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-is-fullrevenue-different-from-revenuecat}
- **It costs less.** FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. RevenueCat charges 1% of all tracked revenue once it passes $2,500 a month ([pricing](https://www.revenuecat.com/pricing)).
- **The server is open source** under AGPL-3.0, so you can read the code that decides who gets access.
- **It is catching up feature by feature.** Paywalls, experiments, targeting, the charts, Customer Center and virtual currencies are built; [What differs](/docs/migrate/what-differs) lists what is still missing next to RevenueCat ([features](https://www.revenuecat.com/pricing)).
- **It is newer.** RevenueCat has a longer track record as a hosted service.

## What does it cost?<a class="h-anchor" href="#what-does-it-cost" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-it-cost}
FullRevenue Cloud has two plans:

- **Pro** costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. It includes every feature, unlimited apps, projects and teammates, organizations, custom roles, single sign-on and email support.
- **Enterprise** has custom pricing from $50,000 a year. It adds SCIM, long audit retention, compliance exports, a 99.9% uptime SLA, 1-hour support for purchase problems and a commercial licence to self-host. [Contact sales](https://up.vocostar.com/contact-sales).

Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month. After your first live sale you have 14 days to start Pro on the Billing page; your app keeps working either way. See [Cloud billing](/docs/guides/cloud-billing) and [which plan has which feature](/docs/guides/enterprise). RevenueCat's Pro plan is free up to $2,500 in monthly tracked revenue and then charges 1% of tracked revenue ([pricing](https://www.revenuecat.com/pricing)).

## Which licenses apply?<a class="h-anchor" href="#which-licenses-apply" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-licenses-apply}
- The server and dashboard are AGPL-3.0.
- The SDK forks keep RevenueCat's MIT license, with FullRevenue's copyright line added for the changes.
- The importer CLI package, the MCP server and the agent skills are MIT.
- The `ee/` folder ([FullRevenue Enterprise](/docs/guides/enterprise)) is under the FullRevenue Enterprise License.

Details are in [LICENSING.md](https://github.com/fullappio/fullrevenue/blob/main/LICENSING.md). If you change the server and let other people use it over a network, AGPL-3.0 asks you to offer them your changed source.

## Which stores are supported?<a class="h-anchor" href="#which-stores-are-supported" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-stores-are-supported}
Receipts are accepted today for four app types:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>App type</th>
<th>Store</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>app_store</code></td>
<td>Apple App Store</td>
</tr>
<tr>
<td><code>mac_app_store</code></td>
<td>Mac App Store</td>
</tr>
<tr>
<td><code>play_store</code></td>
<td>Google Play</td>
</tr>
<tr>
<td><code>test_store</code></td>
<td>FullRevenue Test Store (no real store)</td>
</tr>
<tr>
<td><code>amazon</code></td>
<td>Amazon Appstore (<a href="/docs/guides/amazon-appstore">guide</a>)</td>
</tr>
<tr>
<td><code>stripe</code></td>
<td>Stripe purchases on your own Stripe account: from FullRevenue's hosted checkout (<a href="/docs/guides/web-billing">web billing</a>) or posted by your backend (<a href="/docs/guides/stripe">guide</a>)</td>
</tr>
</tbody>
</table></div>

RevenueCat Billing (`rcb_`) apps can be created, but their receipts answer HTTP 400 with code 7662. Paddle, Roku and Samsung Galaxy Store apps work: see [Paddle](/docs/guides/paddle), [Roku](/docs/guides/roku) and [Galaxy Store](/docs/guides/galaxy-store), and [Projects and apps](/docs/concepts/projects-and-apps).

## Is it production-ready?<a class="h-anchor" href="#is-it-production-ready" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-it-production-ready}
Yes, for the App Store, Stripe and the Test Store today. A real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02: Apple's purchase sheet, Apple's notification into FullRevenue, an `INITIAL_PURCHASE` webhook, access unlocked in the app. A production app has run FullRevenue and RevenueCat side by side since 2026-10-02, with FullRevenue processing its live store notifications and forwarding each one to RevenueCat. Real Stripe test-mode purchases, renewals, failed payments and refunds ran on 2026-10-03, and FullRevenue Cloud has billed real cards since the same day. Google Play, Amazon, Paddle, Roku and Galaxy Store are built and tested against copies of each store's API; their first real purchases are next. The first tagged release is [v2026.10.03](https://github.com/fullappio/fullrevenue/releases/tag/v2026.10.03). Switch safely with the [dual run](/docs/migrate/dual-run): FullRevenue forwards every store notification to RevenueCat until your numbers match. See [Known issues](/docs/help/known-issues).

## Who owns the data?<a class="h-anchor" href="#who-owns-the-data" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-owns-the-data}
On FullRevenue Cloud, FullRevenue stores your customers, purchases, receipts and events for you, and you can read all of them through the dashboard and the REST API. You can download everything a project owns as one archive at any time: see [Move projects and export everything](/docs/guides/move-projects). A server you run yourself keeps its data in your own Postgres: see [Backups](/docs/guides/backups).

## Does it support StoreKit 2?<a class="h-anchor" href="#does-it-support-storekit-2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-it-support-storekit-2}
Yes. The server verifies StoreKit 2 signed transactions (JWS) against Apple's certificate chain. It also accepts StoreKit 1 app receipts, but only when the app's App Store in-app purchase key is set, because an unsigned receipt could be forged. See [Connect the App Store](/docs/guides/app-store).

## Does it support Expo?<a class="h-anchor" href="#does-it-support-expo" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-it-support-expo}
Yes. Install the FullRevenue SDK for React Native, `react-native-purchases`, through an npm alias, so your code imports `react-native-purchases`. An app that ships RevenueCat's `react-native-purchases` can keep it and call `Purchases.setProxyURL` before `configure`. Test Store purchases work in Expo Go and on the web today. See the [React Native guide](/docs/sdks/react-native).

## Does it support current Google Play Billing?<a class="h-anchor" href="#does-it-support-current-google-play-billing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-it-support-current-google-play-billing}
The server reads subscriptions through the Play Developer API (`subscriptionsv2`) and acknowledges purchases, which Google requires within 3 days ([Google docs](https://developer.android.com/google/play/billing/integrate#process)). Which Play Billing Library your app uses is decided by the Android SDK version you ship, whether it is the FullRevenue SDK or RevenueCat's. See [Connect Google Play](/docs/guides/google-play).

## Do I need a FullRevenue SDK?<a class="h-anchor" href="#do-i-need-a-fullrevenue-sdk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-fullrevenue-sdk}
A new app installs the FullRevenue SDK for its platform; it is released for every platform (2026-10-02) and needs no RevenueCat account. An app that already ships the RevenueCat SDK can keep it in proxy mode. The FullRevenue SDKs (MIT) also close gaps proxy mode cannot fix, such as response signing and Android diagnostics going to RevenueCat's servers. See [Connect your app](/docs/getting-started/connect-your-app) and the [SDK guides](/docs/sdks).

## Can I keep my RevenueCat API keys?<a class="h-anchor" href="#can-i-keep-my-revenuecat-api-keys" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-keep-my-revenuecat-api-keys}
Yes. The importer can copy your existing public app keys, so apps already in your users' hands keep working when they switch to your server. See [The importer](/docs/migrate/importer).

## Can I migrate without losing subscribers?<a class="h-anchor" href="#can-i-migrate-without-losing-subscribers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-migrate-without-losing-subscribers}
That is the design goal. Import customers and their current access, forward store notifications so RevenueCat and FullRevenue both stay current, compare them, then ship an app update with the proxy URL. See [Migrate from RevenueCat](/docs/migrate). The importer is not on npm yet; run it from source.

## Do webhooks look the same as RevenueCat's?<a class="h-anchor" href="#do-webhooks-look-the-same-as-revenuecats" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-webhooks-look-the-same-as-revenuecats}
Yes, same body shape and the same `X-RevenueCat-Webhook-Signature` style of header, with the same retry schedule of 5, 10, 20, 40 and 80 minutes ([RevenueCat webhooks](https://www.revenuecat.com/docs/integrations/webhooks)). Some event types are accepted in filters but never sent yet. See [Webhooks](/docs/guides/webhooks).

## Does it have a dashboard?<a class="h-anchor" href="#does-it-have-a-dashboard" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-it-have-a-dashboard}
Yes. On FullRevenue Cloud it is at [up.vocostar.com/login](https://up.vocostar.com/login). It has overview metrics, customers, catalog, webhooks, API keys and setup health.

## Can I test without an App Store or Google Play account?<a class="h-anchor" href="#can-i-test-without-an-app-store-or-google-play-account" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-test-without-an-app-store-or-google-play-account}
Yes, with the Test Store: create a `test_store` app and use its `test_` key. See [Test Store](/docs/guides/test-store).

## What happens to paywalls, experiments and Customer Center?<a class="h-anchor" href="#what-happens-to-paywalls-experiments-and-customer-center" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-to-paywalls-experiments-and-customer-center}
They work with the stock SDKs: build paywalls in the [paywall editor](/docs/guides/paywalls), run [experiments](/docs/guides/experiments) with up to four variants, and set up the [Customer Center](/docs/guides/customer-center). The importer does not copy RevenueCat's paywalls, targeting rules or experiments, so you recreate them in FullRevenue.

## Does the web SDK work?<a class="h-anchor" href="#does-the-web-sdk-work" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-the-web-sdk-work}
`purchases-js` works with Test Store (`test_`) keys against FullRevenue. RevenueCat Billing (`rcb_`) and Paddle purchases do not. For real payments on the web, use FullRevenue's hosted checkout on your Stripe account ([web billing](/docs/guides/web-billing)), or post purchases from your own Stripe checkout from your backend ([Stripe guide](/docs/guides/stripe)). With the stock SDK, turn off analytics events (`flags: { collectAnalyticsEvents: false }`), because the stock SDK sends them to RevenueCat. See the [web guide](/docs/sdks/web).

## Can I sell my app's subscription on the web?<a class="h-anchor" href="#can-i-sell-my-apps-subscription-on-the-web" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-sell-my-apps-subscription-on-the-web}
Yes, on your own Stripe account. Connect Stripe with a restricted key, add a web config, and let FullRevenue create your web products in Stripe. Then share a [purchase link](/docs/guides/purchase-links) for an offering, or publish a multi-step [funnel](/docs/guides/funnels). Buyers pay on Stripe Checkout, and the purchase gives the same entitlements as an in-app purchase. See [Sell on the web with Stripe](/docs/guides/web-billing).

## How does a web purchase reach the app?<a class="h-anchor" href="#how-does-a-web-purchase-reach-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-a-web-purchase-reach-the-app}
Two ways. If the checkout knew the buyer's app user id (a purchase link with `?app_user_id=`, or the iOS paywall's web checkout), the purchase is on that user at once: `customerInfo` shows it the next time the app asks. Otherwise the buyer gets a **redemption link**, on the success page and by email. It opens your app with `<scheme>://redeem_web_purchase?redemption_token=…`, and your app passes it to `Purchases.shared.redeemWebPurchase(...)`. The web purchase then moves to the app's user. See [Redemption links](/docs/guides/redemption-links).

## Can AI agents set it up?<a class="h-anchor" href="#can-ai-agents-set-it-up" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-ai-agents-set-it-up}
Yes. The MCP server can run at, for example, `https://mcp.example.com/mcp`: your client signs in with OAuth, or sends a secret key. It has 17 tools for the catalog, customers, access grants, webhooks and import status ([crates/fr-mcp](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp)). The local version is on npm: `fullrevenue-mcp`. Agent skills for Claude Code, Codex and Cursor are in [fullappio/fullrevenue](https://github.com/fullappio/fullrevenue).

## Where do I report a bug?<a class="h-anchor" href="#where-do-i-report-a-bug" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-do-i-report-a-bug}
Open an issue on [GitHub](https://github.com/fullappio/fullrevenue/issues). Report security problems privately through the repository's Security tab, or open [a GitHub security advisory](https://github.com/fullappio/fullrevenue/security/advisories/new).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [What is FullRevenue?](/docs/getting-started)
- [Known issues](/docs/help/known-issues)
- [Blog: Introducing FullRevenue](/blog/introducing-fullrevenue)
