+++
title = "Leave RevenueCat with a Flutter or React Native app | FullRevenue Blog"
description = "How a Flutter, React Native or Expo app on both stores moves off RevenueCat: what it costs at $30K to $100K a month, the code change, the dual run and the risks."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "leave-revenuecat-flutter-react-native"
path = "/blog/leave-revenuecat-flutter-react-native"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Leave RevenueCat with a Flutter or React Native app {#leave-revenuecat-with-a-flutter-or-react-native-app}

A Flutter, React Native or Expo app that sells on both the App Store and Google Play can leave RevenueCat without rewriting its purchase code. The RevenueCat SDK has a proxy URL setting, so the app keeps `purchases_flutter` or `react-native-purchases` and points it at another backend that speaks the same protocol, such as FullRevenue. The real work is outside the code: importing customers, sending both stores' notifications to the new backend while old app versions still talk to RevenueCat, and cutting over once the two agree.

This post is for teams that make $30,000 or more a month on two stores. It shows what RevenueCat costs at that size, the exact code change for Flutter and React Native, the steps for each store, what does not move, and where the risks are. Every fact about RevenueCat, Apple and Google links its source and was checked on November 9, 2026.

![A table of monthly fees at $30K, $50K and $100K of revenue for RevenueCat and FullRevenue Cloud, next to the four steps of a move: import, dual run, app update and cutover](/blog/assets/leave-revenuecat-flutter-react-native/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Cost at your size:** RevenueCat charges 1% of all tracked revenue once you reach $2,500 a month, so $30,000 costs $300 a month and $100,000 costs $1,000 ([RevenueCat](https://www.revenuecat.com/pricing)). FullRevenue Cloud costs $100 and $450 at the same levels.
- **Code change:** one call before `configure`. Flutter and React Native both use `await Purchases.setProxyURL(...)`, plus one `syncPurchases()` call on first launch after the update ([SDK changes](/docs/migrate/sdk-changes)).
- **Two stores, two notification paths:** App Store Connect takes one notification URL per environment, so FullRevenue receives Apple's notifications and forwards them to RevenueCat. Google Play can send one topic to two push subscriptions.
- **Old app versions keep working.** Customers who never update keep talking to RevenueCat, which stays correct because it still receives every notification.
- **What does not move:** store credentials, paywalls, experiments and virtual currency balances. You enter or rebuild them in the new backend.

## What RevenueCat costs a two-store app at $30K to $100K<a class="h-anchor" href="#what-revenuecat-costs-a-two-store-app-at-30k-to-100k" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-revenuecat-costs-a-two-store-app-at-30k-to-100k}

RevenueCat's Pro plan is free until monthly tracked revenue reaches $2,500, and then costs 1% of what you track ([RevenueCat](https://www.revenuecat.com/pricing)). A RevenueCat staff member confirmed that the 1% applies to all of it, not only the part above $2,500 ([RevenueCat community](https://community.revenuecat.com/general-questions-7/questions-about-pro-plan-payments-3618)). The fee is on everything RevenueCat tracks for you, so an app that makes $20,000 on iOS and $10,000 on Android pays 1% of $30,000.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Monthly revenue, both stores</th>
<th>RevenueCat a month</th>
<th>RevenueCat a year</th>
<th>FullRevenue Cloud a month</th>
<th>FullRevenue Cloud a year</th>
</tr>
</thead>
<tbody>
<tr>
<td>$30,000</td>
<td>$300</td>
<td>$3,600</td>
<td>$100</td>
<td>$1,200</td>
</tr>
<tr>
<td>$50,000</td>
<td>$500</td>
<td>$6,000</td>
<td>$200</td>
<td>$2,400</td>
</tr>
<tr>
<td>$75,000</td>
<td>$750</td>
<td>$9,000</td>
<td>$325</td>
<td>$3,900</td>
</tr>
<tr>
<td>$100,000</td>
<td>$1,000</td>
<td>$12,000</td>
<td>$450</td>
<td>$5,400</td>
</tr>
</tbody>
</table></div>

FullRevenue Cloud's Pro plan costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, and never more than $999 a month ([pricing](https://up.vocostar.com/pricing)). The [RevenueCat fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) runs the same numbers for your revenue, and [the comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) lists the feature differences. Our post on [RevenueCat pricing](/blog/revenuecat-pricing-explained) explains how the 1% compares with the store's own cut.

At $100,000 a month the gap is $6,600 a year. That is real money, but it is not enough by itself to justify a risky move. The rest of this post is about making the move safe.

## What RevenueCat is still better at<a class="h-anchor" href="#what-revenuecat-is-still-better-at" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-revenuecat-is-still-better-at}

You should know what you give up before you decide. RevenueCat has a SOC 2 Type II report, audited each year by an independent firm ([RevenueCat](https://www.revenuecat.com/security-and-compliance)), and many years of production traffic. FullRevenue has no SOC 2 report, no published uptime history, and has not yet run a real Google Play purchase end to end. If your company needs a SOC 2 report from every vendor, RevenueCat is the safer choice today.

## The code change in a Flutter app<a class="h-anchor" href="#the-code-change-in-a-flutter-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-code-change-in-a-flutter-app}

Flutter apps keep the `purchases_flutter` package from pub.dev. Add the proxy URL before `configure`, and call `syncPurchases()` once after the update, so purchases made while the app talked to RevenueCat reach the new backend ([SDK changes](/docs/migrate/sdk-changes#flutter)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Dart</span><button type="button" class="copy" aria-label="Copy Dart code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="dart"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'dart:io'</span><span style="color:var(--code-keyword)"> show</span><span style="color:var(--code-fg)"> Platform</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'package:purchases_flutter/purchases_flutter.dart'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-keyword)">void</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">initPurchases</span><span style="color:var(--code-fg)">() </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // FullRevenue Cloud's address. Await it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">setProxyURL</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">'https://up.vocostar.com'</span><span style="color:var(--code-fg)">)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-type)">PurchasesConfiguration</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-type)">Platform</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">isIOS </span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-string)"> 'appl_...'</span><span style="color:var(--code-punct)"> :</span><span style="color:var(--code-string)"> 'goog_...'</span><span style="color:var(--code-fg)">))</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // Once, on the first launch after this update.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">syncPurchases</span><span style="color:var(--code-fg)">()</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

Your public SDK keys stay the same, because the importer copies them. One limit matters for Flutter teams: RevenueCat's web plugin for Flutter ignores `setProxyURL`, so a Flutter web build would still call RevenueCat. iOS and Android builds work with the stock package. If you ship Flutter web, use the [FullRevenue SDK for Flutter](/docs/sdks/flutter), which fixes this.

## The code change in a React Native or Expo app<a class="h-anchor" href="#the-code-change-in-a-react-native-or-expo-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-code-change-in-a-react-native-or-expo-app}

React Native and Expo apps keep `react-native-purchases`. The change is the same shape ([SDK changes](/docs/migrate/sdk-changes#react-native-and-expo)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="ts"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> Platform </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">react-native</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> Purchases </span><span style="color:var(--code-keyword)">from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">react-native-purchases</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> initPurchases</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // FullRevenue Cloud's address. Await it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">setProxyURL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">https://up.vocostar.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-property)"> apiKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Platform</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">OS </span><span style="color:var(--code-punct)">===</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">ios</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> ?</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> :</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">goog_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // Once, on the first launch after this update.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">syncPurchasesForResult</span><span style="color:var(--code-punct)">();</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

The proxy URL works on iOS, Android, Expo Go and the web with the stock package ([SDKs](/docs/sdks)). If you set `entitlementVerificationMode` to `INFORMATIONAL` or `ENFORCED`, set it back to the default, because FullRevenue signs responses with its own key rather than RevenueCat's.

Because the change is in JavaScript, Expo teams sometimes ask whether an over-the-air update is enough. Treat this as a normal store release. It changes where purchases are sent, and you want a build you have tested end to end in TestFlight and a Play testing track before customers get it.

## The steps for two stores<a class="h-anchor" href="#the-steps-for-two-stores" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-steps-for-two-stores}

The move has four phases, and the [migration guide](/docs/migrate) covers each in detail.

1. **Import.** Run `fullrevenue-cli import --from-revenuecat`. It copies your products, entitlements, offerings, customers, subscriptions, purchases and public SDK keys ([importer](/docs/migrate/importer)). Then enter each app's App Store In-App Purchase key and Google Play service account, because RevenueCat's API does not return store credentials. Run the importer again so it can confirm Apple transaction IDs and look up Google purchase tokens.
2. **Dual run.** App Store Connect accepts one production and one sandbox notification URL per app ([Apple](https://developer.apple.com/documentation/appstoreservernotifications/enabling-app-store-server-notifications)), so point it at FullRevenue and let FullRevenue forward the exact body to RevenueCat. Google Play publishes to one Pub/Sub topic ([Google](https://developer.android.com/google/play/billing/getting-ready#configure-rtdn)), and a topic can have several push subscriptions ([Google Cloud](https://cloud.google.com/pubsub/docs/subscriber)), so add a second push subscription for FullRevenue and leave RevenueCat's in place ([dual run](/docs/migrate/dual-run)).
3. **App update.** Ship the code change above to both stores. Customers who update talk to FullRevenue. Customers who do not update keep talking to RevenueCat, and both systems see every renewal, refund and cancellation.
4. **Cutover.** When `fullrevenue-cli import verify` shows no differences and few customers run old versions, create your webhooks in FullRevenue, turn off RevenueCat's, remove the forwarding, and close the RevenueCat project ([cutover checklist](/docs/migrate/cutover-checklist)).

RevenueCat's own export guide gives the same warnings from its side. It says to keep RevenueCat connected until the new provider can validate imported subscriptions, and notes that removing RevenueCat from a new release does not change the versions already on customers' devices ([RevenueCat](https://www.revenuecat.com/docs/revenuecat-support/common-tickets/export-data-or-migrate-away)).

## Google Play needs the most care<a class="h-anchor" href="#google-play-needs-the-most-care" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-play-needs-the-most-care}

Apple identifies each subscription by its original transaction ID, and the importer brings those over directly. Google Play is harder. RevenueCat's self-service exports do not include raw Google Play purchase tokens ([RevenueCat](https://www.revenuecat.com/docs/revenuecat-support/common-tickets/export-data-or-migrate-away)), and its API gives only order IDs. Without a token, a new backend cannot ask Google about a subscription.

FullRevenue fills the gap in four ways: it looks the tokens up with your service account, reads them from a CSV you pass, takes them from Google's next renewal notification, or receives them when the updated app calls `syncPurchases()` ([Google Play purchase tokens](/docs/migrate/importer#google-play-purchase-tokens)). Customers keep access in the meantime, because the imported subscription is already active. If you can get a store migration file from RevenueCat support that includes the tokens, pass it in and the gap closes at once.

## What does not move<a class="h-anchor" href="#what-does-not-move" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-not-move}

- **Paywalls, targeting rules and experiments.** FullRevenue has [paywalls](/docs/guides/paywalls) with a visual editor and [targeting and experiments](/docs/guides/targeting-and-experiments), but the importer does not copy RevenueCat's. If you use RevenueCat Paywalls, rebuild them before the app update.
- **Virtual currency balances.** FullRevenue has virtual currencies, but the importer does not copy RevenueCat's balances, so plan how you will carry them over.
- **Integrations other than webhooks.** Recreate them, and create webhooks at cutover.
- **Refunded subscriptions.** RevenueCat's API v2 subscription object does not show refunds, so a refunded subscription imports as expired.
- **RevenueCat Billing renewals.** If you sell on the web through RevenueCat Billing, those subscriptions keep renewing there.

The full list is in [What differs from RevenueCat](/docs/migrate/what-differs).

## The risks, and how the plan handles them<a class="h-anchor" href="#the-risks-and-how-the-plan-handles-them" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-risks-and-how-the-plan-handles-them}

**A purchase bug that drops sales.** The RevenueCat SDK treats a 4xx answer to a posted purchase as final and stops retrying it, while a 5xx makes it keep the purchase and try again. FullRevenue answers any temporary problem with a 5xx, so a bad moment on the server delays a purchase instead of losing it ([receipt errors](/docs/help/receipt-errors-4xx-vs-5xx)).

**Losing subscribers during the move.** The dual run keeps both systems current, so neither one has a gap. You can stop at any point before cutover and RevenueCat still has every event.

**A young vendor disappearing.** The server is open source under AGPL-3.0, and a full export moves every table to another FullRevenue server, including one you run yourself with Docker and Postgres ([move projects](/docs/guides/move-projects)). Our post on [vendor shutdowns](/blog/in-app-purchase-vendor-shutdown) explains what the stores keep running in any case.

**Where FullRevenue stands today.** A real App Store sandbox purchase has run end to end against FullRevenue Cloud on a physical iPhone, and FullRevenue processes the live production notifications of one real app in a dual run with RevenueCat. No real Google Play purchase has run end to end yet; Play handling is tested against a copy of Google's API. For a two-store app, that means you should run the dual run long enough to see Google renewals match on both sides before you cut over.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source backend for in-app purchases that works with the RevenueCat SDK. The importer, the dual run and the `import verify` check exist to make this move dull and safe. The [switching guide](https://up.vocostar.com/migrate-from-revenuecat) shows the whole path on one page.

New apps that have never used RevenueCat install the [FullRevenue SDK](/docs/sdks). Its code says `import RevenueCat` because it is built from RevenueCat's MIT-licensed SDK, and it needs no RevenueCat account. Our [Flutter tutorial](/blog/flutter-in-app-purchases-tutorial) and [React Native and Expo tutorial](/blog/react-native-expo-subscriptions-tutorial) start from zero.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month. See [pricing](https://up.vocostar.com/pricing).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Do I have to rewrite my Flutter or React Native purchase code to leave RevenueCat?<a class="h-anchor" href="#do-i-have-to-rewrite-my-flutter-or-react-native-purchase-code-to-leave-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-have-to-rewrite-my-flutter-or-react-native-purchase-code-to-leave-revenuecat}

No. You keep `purchases_flutter` or `react-native-purchases`, add `setProxyURL` before `configure`, and call `syncPurchases()` once after the update. Your offerings, entitlements and SDK keys come over with the importer ([SDK changes](/docs/migrate/sdk-changes)).

### How much does RevenueCat cost at $50,000 a month?<a class="h-anchor" href="#how-much-does-revenuecat-cost-at-50000-a-month" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-much-does-revenuecat-cost-at-50000-a-month}

$500 a month, or $6,000 a year, because RevenueCat charges 1% of all tracked revenue once you pass $2,500 a month ([RevenueCat](https://www.revenuecat.com/pricing)). FullRevenue Cloud costs $200 a month at the same revenue.

### What happens to customers on old app versions?<a class="h-anchor" href="#what-happens-to-customers-on-old-app-versions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-to-customers-on-old-app-versions}

They keep talking to RevenueCat. During the dual run, RevenueCat still receives every App Store and Google Play notification, so their access stays correct until they update or until you cut over ([dual run](/docs/migrate/dual-run)).

### Can I export Google Play purchase tokens from RevenueCat?<a class="h-anchor" href="#can-i-export-google-play-purchase-tokens-from-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-export-google-play-purchase-tokens-from-revenuecat}

Not from the self-service exports, which leave raw purchase tokens out. RevenueCat support can prepare a store migration file with store identifiers on request ([RevenueCat](https://www.revenuecat.com/docs/revenuecat-support/common-tickets/export-data-or-migrate-away)). FullRevenue can also look the tokens up with your service account.

### Does the proxy URL work in Expo Go?<a class="h-anchor" href="#does-the-proxy-url-work-in-expo-go" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-the-proxy-url-work-in-expo-go}

Yes. With the stock `react-native-purchases` package, `setProxyURL` works on iOS, Android, Expo Go and the web ([SDKs](/docs/sdks)). Test the release itself in a development build on TestFlight and a Play testing track before you ship it.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
