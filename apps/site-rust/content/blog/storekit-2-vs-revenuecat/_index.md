+++
title = "Do you still need RevenueCat with StoreKit 2? | FullRevenue Blog"
description = "StoreKit 2 handles purchases on the device. See what it covers, what still needs a server, and how to choose between building, RevenueCat and open source."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "storekit-2-vs-revenuecat"
path = "/blog/storekit-2-vs-revenuecat"
active_nav = "/blog"
og_type = "article"
image = "og/blog/storekit-2-vs-revenuecat.png"
image_width = 1200
image_height = 630
image_alt = "Do you still need RevenueCat with StoreKit 2? | FullRevenue Blog"
modified = "2026-11-23"
+++


# Do you still need RevenueCat with StoreKit 2? {#do-you-still-need-revenuecat-with-storekit-2}

You do not need RevenueCat to sell an iOS subscription. StoreKit 2 loads products, runs the purchase, verifies the signed transaction on the device and tells you what the customer owns. You do need a backend once you have Android or web customers, once you want events and charts, or once you want to react to refunds and billing failures while the app is closed. That backend can be code you write, RevenueCat, or an open-source server such as FullRevenue.

This post lists what StoreKit 2 gives you, what it leaves out, and how the three options compare. We build a RevenueCat alternative, so every RevenueCat and Apple fact below links its source and was checked in October 2026.

![Two columns: what StoreKit 2 does on the device, and what needs a server](/blog/assets/storekit-2-vs-revenuecat/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **iOS only, small app:** StoreKit 2 alone works. Apple gives you products, purchase, offer code and promotional offer APIs, and entitlements.
- **Android or web too:** you need a server to give one customer one set of entitlements across stores.
- **Events and charts:** StoreKit does not send webhooks or draw MRR. A server does.
- **Refunds:** Apple asks your server, not your app, for consumption data, and you have 12 hours to answer ([Apple](https://developer.apple.com/documentation/appstoreserverapi/send-consumption-information)).
- **Cost:** RevenueCat is free to $2,500 in monthly tracked revenue, then 1% ([RevenueCat](https://www.revenuecat.com/pricing/)). FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month.

## What does StoreKit 2 give you on the device?<a class="h-anchor" href="#what-does-storekit-2-give-you-on-the-device" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-storekit-2-give-you-on-the-device}

StoreKit 2 is Apple's Swift API for in-app purchases. For subscriptions, it covers these jobs:

- **Products.** `Product.products(for:)` requests product data from the App Store ([Apple](https://developer.apple.com/documentation/storekit/product/products%28for:%29)).
- **Store views.** `SubscriptionStoreView` shows a subscription group's names, prices and a buy button ([Apple](https://developer.apple.com/documentation/storekit/subscriptionstoreview)).
- **Verified transactions.** StoreKit validates transactions and returns them as verified results ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).
- **Entitlements.** `Transaction.currentEntitlements` emits the latest transaction for each subscription in the `subscribed` or `inGracePeriod` state, and leaves out refunded or revoked ones ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)).
- **Outside purchases.** `Transaction.updates` delivers offer code redemptions, Ask to Buy approvals and purchases from other devices while the app runs ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).
- **Offers.** Offer code sheets, promotional offers and win-back offers ([offer codes](/blog/ios-subscription-offer-codes), [promotional offers](/blog/ios-promotional-offers-signature)).
- **Testing.** Local StoreKit testing in Xcode ([testing guide](/blog/sandbox-testing-in-app-purchases)).

A working "is the user Pro" check is short:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> isPro</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> -></span><span style="color:var(--code-type)"> Bool</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Transaction.currentEntitlements </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> transaction</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> result,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">           transaction.productID </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> ||</span><span style="color:var(--code-fg)"> transaction.productID </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_annual</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            return</span><span style="color:var(--code-constant)"> true</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-constant)"> false</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

For one iOS app with one subscription, that and a `Transaction.updates` listener are enough to ship.

## What does StoreKit 2 not do?<a class="h-anchor" href="#what-does-storekit-2-not-do" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-storekit-2-not-do}

StoreKit lives on the device and talks to Apple. These jobs need something on a server.

![Table of needs: other stores, closed-app events, refund answers, webhooks and analytics, remote paywalls, with what a server does for each](/blog/assets/storekit-2-vs-revenuecat/needs-a-server.svg)

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Need</th>
<th>On the device with StoreKit 2</th>
<th>What a server adds</th>
</tr>
</thead>
<tbody>
<tr>
<td>Same customer on iOS, Android and web</td>
<td>Entitlements are for Apple purchases</td>
<td>One customer record with entitlements from every store</td>
</tr>
<tr>
<td>Learn about a renewal or refund while the app is closed</td>
<td><code>Transaction.updates</code> fires only while the app runs</td>
<td>Apple's server notifications arrive at your server in real time (<a href="https://developer.apple.com/documentation/appstoreserverapi">Apple</a>)</td>
</tr>
<tr>
<td>Answer a refund request</td>
<td>Nothing</td>
<td>Reply to <code>CONSUMPTION_REQUEST</code> within 12 hours (<a href="https://developer.apple.com/documentation/appstoreserverapi/send-consumption-information">Apple</a>)</td>
</tr>
<tr>
<td>Send purchase events to your backend or tools</td>
<td>Nothing</td>
<td>Webhooks and integrations</td>
</tr>
<tr>
<td>Revenue, MRR, churn and cohort charts</td>
<td>Nothing</td>
<td>Computed from every transaction</td>
</tr>
<tr>
<td>Change paywalls and offerings without a release</td>
<td>Nothing</td>
<td>Remote offerings, targeting and experiments</td>
</tr>
<tr>
<td>Trust a purchase in your own backend</td>
<td>The device verifies, your backend cannot</td>
<td>Server-side verification (<a href="/blog/server-side-receipt-validation">how it works</a>)</td>
</tr>
</tbody>
</table></div>

Apple's App Store Server API is built for this. It works whether or not the app is installed, returns transaction history and subscription status, and sends refund and renewal information ([Apple](https://developer.apple.com/documentation/appstoreserverapi)). Google Play has the same split: your app handles the purchase flow, but Google recommends processing purchases in your backend for better security, and an unacknowledged purchase is refunded after three days ([Android Developers](https://developer.android.com/google/play/billing/lifecycle/subscriptions)).

## What does RevenueCat add, and does it still use StoreKit 2?<a class="h-anchor" href="#what-does-revenuecat-add-and-does-it-still-use-storekit-2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-revenuecat-add-and-does-it-still-use-storekit-2}

RevenueCat's iOS SDK uses StoreKit 2 by default since version 5.0, and RevenueCat's backend then reads Apple's data with your In-App Purchase key ([RevenueCat](https://www.revenuecat.com/docs/sdk-guides/ios-native-4x-to-5x-migration)). So the question is not StoreKit 2 versus RevenueCat. RevenueCat wraps StoreKit 2 and Google Play Billing in one SDK and adds the server.

Its pricing page lists what that includes: open-source SDKs, a unified subscription backend, a REST API, paywalls and A/B testing, integrations with attribution and analytics tools, webhooks, and more than 40 metrics ([RevenueCat pricing](https://www.revenuecat.com/pricing/)).

Where RevenueCat is stronger today: FullRevenue launched in September 2026, and RevenueCat's docs say it maintains SOC 2 compliance ([RevenueCat](https://www.revenuecat.com/docs/welcome/set-up-revenuecat/hackerone)). If you need a security audit report on day one, that is a real reason to pick RevenueCat.

## Build, buy or use open source?<a class="h-anchor" href="#build-buy-or-use-open-source" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#build-buy-or-use-open-source}

![Three columns compare building your own backend, RevenueCat, and FullRevenue on cost, where the server runs, app code, and what each is stronger at](/blog/assets/storekit-2-vs-revenuecat/build-buy-open-source.svg)

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Build it</th>
<th>RevenueCat</th>
<th>FullRevenue</th>
</tr>
</thead>
<tbody>
<tr>
<td>Cost</td>
<td>Your engineering time</td>
<td>Free to $2,500 in monthly tracked revenue, then 1% of all of it</td>
<td>Pro: $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month</td>
</tr>
<tr>
<td>Server</td>
<td>You write and run it</td>
<td>Hosted by RevenueCat</td>
<td>Hosted by FullRevenue</td>
</tr>
<tr>
<td>Your app code</td>
<td>StoreKit 2 and Play Billing</td>
<td>RevenueCat SDK</td>
<td>The same RevenueCat SDK, with a proxy URL</td>
</tr>
<tr>
<td>Stronger at</td>
<td>Full control, no vendor</td>
<td>An established product with SOC 2</td>
<td>Open source, you own the data, and Pro costs $0 until your apps make $10,000 a month</td>
</tr>
</tbody>
</table></div>

If you build, plan for each of these parts: verify Apple's signed transactions, call the App Store Server API with signed tokens, receive and verify notifications V2, call Google's `subscriptionsv2` API, acknowledge purchases within three days, handle Pub/Sub, merge identities across stores, send webhooks with retries, and compute metrics. Our [server-side validation guide](/blog/server-side-receipt-validation) walks through the first half and shows how much code it is.

## How do I decide?<a class="h-anchor" href="#how-do-i-decide" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-decide}

Use these four checks.

1. **One store, no outside systems.** StoreKit 2 alone is fine. Add a backend when you add a second store.
2. **A second store, or web checkout.** Use a server. Writing your own is the slowest option for a small team.
3. **Revenue near the point where a percentage fee hurts.** Compare the bill. At $50,000 of monthly tracked revenue RevenueCat's fee is $500 a month ([our pricing explainer](/blog/revenuecat-pricing-explained)). FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month.
4. **Data ownership or regulated data.** Ask about [Enterprise](https://up.vocostar.com/pricing), which adds data location settings and a contract.

You can also start with StoreKit 2 and add a server later. RevenueCat documents a mode for apps that make purchases with their own StoreKit code, where the SDK only tracks them ([RevenueCat](https://www.revenuecat.com/docs/sdk-guides/ios-native-4x-to-5x-migration)).

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source server that speaks the RevenueCat SDK's protocol. You keep the RevenueCat SDK, point its `proxyURL` at FullRevenue, and keep your offerings and customers. The SwiftUI code is the same as with RevenueCat ([SwiftUI tutorial](/blog/swiftui-subscriptions-tutorial)). What you get on the server side:

- Entitlements across the [App Store](https://up.vocostar.com/stores/app-store), [Google Play](https://up.vocostar.com/stores/google-play) and [Stripe](https://up.vocostar.com/stores/stripe) in one customer record.
- [Webhooks](https://up.vocostar.com/features/webhooks) and [integrations](https://up.vocostar.com/integrations/slack) with RevenueCat's event names.
- [Refund Control](https://up.vocostar.com/features/refund-control), which answers Apple's consumption request for you.
- [Charts](https://up.vocostar.com/charts/mrr), [paywalls](https://up.vocostar.com/features/paywalls) and [experiments](https://up.vocostar.com/features/experiments).
- The [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and the [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) show the cost side by side.

The limits matter too. FullRevenue launched in 2026, has far less production history than RevenueCat, and has no SOC 2 report. Test your app in each store's sandbox before launch.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Is StoreKit 2 enough for a subscription app?<a class="h-anchor" href="#is-storekit-2-enough-for-a-subscription-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-storekit-2-enough-for-a-subscription-app}

For an iOS-only app that needs no events, charts or cross-platform accounts, yes. StoreKit 2 handles products, purchases, offers and entitlements on the device. You need a server for everything that happens when the app is closed or on another platform.

### Do I need a server to verify StoreKit 2 transactions?<a class="h-anchor" href="#do-i-need-a-server-to-verify-storekit-2-transactions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-server-to-verify-storekit-2-transactions}

StoreKit verifies transactions on the device. You need a server when your backend must trust the purchase, for example to give access to content or an API. Apple's App Store Server API and notifications are made for that ([Apple](https://developer.apple.com/documentation/appstoreserverapi)).

### Does RevenueCat still add value if I use StoreKit 2?<a class="h-anchor" href="#does-revenuecat-still-add-value-if-i-use-storekit-2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-revenuecat-still-add-value-if-i-use-storekit-2}

Yes, because it is a server and a set of tools around StoreKit and Google Play Billing, and its own iOS SDK uses StoreKit 2 ([RevenueCat](https://www.revenuecat.com/docs/sdk-guides/ios-native-4x-to-5x-migration)). The value is cross-platform entitlements, webhooks, charts, paywalls and experiments.

### How much does RevenueCat cost compared with building my own?<a class="h-anchor" href="#how-much-does-revenuecat-cost-compared-with-building-my-own" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-much-does-revenuecat-cost-compared-with-building-my-own}

RevenueCat's page says nothing is due up to $2,500 in monthly tracked revenue, then 1% ([RevenueCat](https://www.revenuecat.com/pricing/)). Building your own costs engineering time up front, plus running and updating the server as Apple and Google change their APIs.

### Can I move from RevenueCat to an open-source server?<a class="h-anchor" href="#can-i-move-from-revenuecat-to-an-open-source-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-move-from-revenuecat-to-an-open-source-server}

Yes. FullRevenue imports your data and works with the same SDK, so the app change is the proxy URL. See [migrating without losing a subscriber](/blog/migrating-from-revenuecat-without-data-loss).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
