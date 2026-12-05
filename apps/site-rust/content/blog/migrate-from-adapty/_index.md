+++
title = "Migrate from Adapty to an open-source backend (FullRevenue)"
description = "Move an app from Adapty to FullRevenue: swap the SDK, re-sync active subscribers from store receipts, reroute store notifications and run both side by side."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "migrate-from-adapty"
path = "/blog/migrate-from-adapty"
active_nav = "/blog"
og_type = "article"
image = "og/blog/migrate-from-adapty.png"
image_width = 1200
image_height = 630
image_alt = "Migrate from Adapty to an open-source backend (FullRevenue)"
modified = "2026-11-23"
+++


# Migrate from Adapty to an open-source backend (FullRevenue) {#migrate-from-adapty-to-an-open-source-backend-fullrevenue}

You can move an app from Adapty to FullRevenue in four steps: rebuild the catalog, swap the Adapty SDK for the FullRevenue SDK, send store notifications to FullRevenue, and let active subscribers re-sync when the updated app posts their store receipts. There is no one-command import. FullRevenue's importer reads RevenueCat projects only, so an Adapty move is an SDK swap with a side-by-side run, not a data copy.

This post gives the order of work, what to rebuild by hand, and how to run both systems until the last old app version fades out. It is for apps that use Adapty today and want an open-source backend that works with the RevenueCat SDK. Facts about Adapty come from its public docs and were checked in October 2026.

![Four steps to leave Adapty: rebuild the catalog, swap the SDK, route store notifications, re-sync receipts](/blog/assets/migrate-from-adapty/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **No importer for Adapty.** FullRevenue's `fullrevenue-cli import` command reads RevenueCat projects only ([importer docs](https://up.vocostar.com/docs/migrate/importer)). For Adapty you recreate products, entitlements and offerings in FullRevenue.
- **Subscribers move by receipt.** Adapty's own migration guide says users move when they open a version with the new SDK ([Adapty docs](https://adapty.io/docs/migrate-to-adapty-from-another-solutions.md)). The same mechanism works in the other direction: the updated app posts each customer's store purchases to FullRevenue.
- **Apple allows two notification URLs per app**, one for production and one for sandbox ([Apple](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/enter-server-urls-for-app-store-server-notifications)). Point them at FullRevenue and forward the body to Adapty while old app versions remain.
- **Your code changes.** Adapty's `getProfile()` and access levels become the FullRevenue SDK's customer info and entitlements, and your webhook handler reads RevenueCat's payload shape.
- **Cost.** Adapty is free while you earn under $5K a month, then 1% of monthly revenue ([Adapty pricing](https://adapty.io/pricing/)). FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month.

## What does FullRevenue import from Adapty?<a class="h-anchor" href="#what-does-fullrevenue-import-from-adapty" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-fullrevenue-import-from-adapty}

Nothing, and it is better to say so up front. The importer calls RevenueCat's API and writes the result into FullRevenue ([the importer](https://up.vocostar.com/docs/migrate/importer)). It has no Adapty reader.

What you do instead is rebuild the small things and let the large thing, the subscriber list, rebuild itself.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Item</th>
<th>How it moves</th>
</tr>
</thead>
<tbody>
<tr>
<td>Store products</td>
<td>They stay in App Store Connect and Google Play. You keep the same product ids</td>
</tr>
<tr>
<td>Entitlements</td>
<td>Adapty calls them access levels. Create the same ones in FullRevenue and attach the same products</td>
</tr>
<tr>
<td>Offerings and packages</td>
<td>Recreate by hand in <strong>Product catalog</strong></td>
</tr>
<tr>
<td>Paywalls</td>
<td>Rebuild from a FullRevenue template, or keep your own screen in the app</td>
</tr>
<tr>
<td>Active subscribers</td>
<td>Re-sync from store receipts when the updated app launches</td>
</tr>
<tr>
<td>Purchase history for charts</td>
<td>Not imported. Charts fill from the day you start. Keep Adapty read-only for old reports</td>
</tr>
<tr>
<td>Webhooks and integrations</td>
<td>Create them in FullRevenue at cutover</td>
</tr>
<tr>
<td>User ids</td>
<td>Reuse the id you gave Adapty as <code>customerUserId</code> as the app user id in FullRevenue</td>
</tr>
</tbody>
</table></div>

Adapty offers a server-side API with a profile endpoint and a CSV export of analytics such as MRR, churn and cohorts ([server-side API](https://adapty.io/docs/api-adapty.md), [analytics export](https://adapty.io/docs/export-analytics-api.md)). Use them to keep a record of your history before you switch Adapty off. FullRevenue does not read that export.

## How do you swap the SDK?<a class="h-anchor" href="#how-do-you-swap-the-sdk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-swap-the-sdk}

You replace Adapty's calls with the FullRevenue SDK. It is published for every platform (2026-10-02), and on FullRevenue Cloud it needs only your app's key. On iOS, add the Swift package `https://github.com/RevenueCat/purchases-ios` at exact version `5.91.0`, or `pod 'RevenueCat', '5.91.0'`. The [SDK guides](https://up.vocostar.com/docs/sdks) give the install line for every other platform.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Before: Adapty</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> profile </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Adapty.</span><span style="color:var(--code-function)">getProfile</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> profile.accessLevels</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">premium</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]?</span><span style="color:var(--code-fg)">.isActive </span><span style="color:var(--code-punct)">??</span><span style="color:var(--code-constant)"> false</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// After: the FullRevenue SDK (import RevenueCat)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">customerInfo</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> customerInfo.entitlements</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]?</span><span style="color:var(--code-fg)">.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span></code></pre></div>

Adapty's code uses `Adapty.getProfile()` and `profile.accessLevels[...]` ([Adapty docs](https://adapty.io/docs/ios-check-subscription-status.md)). The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account. If you self-host, set `Purchases.proxyURL` to your server before `configure` and turn entitlement verification off, as the [iOS guide](https://up.vocostar.com/docs/sdks/ios) shows.

Three details save a bad week:

1. **Pass the same user id.** Call `Purchases.logIn("<your user id>")` with the value you used as Adapty's `customerUserId` ([Adapty docs](https://adapty.io/docs/identifying-users.md)). Purchases follow the customer, not the device. See [how customers and app user ids work](https://up.vocostar.com/docs/concepts/customers-and-app-user-ids).
2. **Call `syncPurchases()` once** on the first launch after the update. It sends the device's store purchases to FullRevenue, so current subscribers keep access even though their history was never imported.
3. **Add store credentials first.** FullRevenue needs your App Store in-app purchase key and a Google Play service account to verify purchases. Without them, StoreKit 1 receipts fail with an error the SDK retries ([store setup](https://up.vocostar.com/docs/guides/app-store)).

## How do active subscribers re-sync?<a class="h-anchor" href="#how-do-active-subscribers-re-sync" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-active-subscribers-re-sync}

Each customer re-syncs the first time they open the updated app. The SDK posts their store receipt, FullRevenue verifies it with Apple or Google, and the entitlement turns on. Nobody needs to sign in again.

Subscribers who do not open the new version stay on Adapty. That is why the overlap matters. Apple keeps sending their renewals and refunds to the notification URL on file, and your backend still needs to know about them.

## How do you route store notifications?<a class="h-anchor" href="#how-do-you-route-store-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-route-store-notifications}

Send them to FullRevenue first and forward the exact body to Adapty. App Store Connect holds one production URL and one sandbox URL per app, and either can carry only one destination, so one system has to be in front ([Apple](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/enter-server-urls-for-app-store-server-notifications)).

![Apple sends notifications to FullRevenue, which stores them and forwards the body to Adapty](/blog/assets/migrate-from-adapty/forwarding.svg)

**App Store.**

1. Copy the notification URL from the app page in FullRevenue.
2. Copy Adapty's URL from its dashboard. Adapty provides it, and tells you to paste it into both the production and sandbox fields. It also says the URL works like a credential: anyone who has it can post a payload to it ([Adapty docs](https://adapty.io/docs/enable-app-store-server-notifications.md)).
3. Set the FullRevenue app's **Forward notifications** field to Adapty's URL.
4. In App Store Connect, set both URLs to FullRevenue's, version 2.

**Google Play.** Adapty creates the Pub/Sub topic in your own Google Cloud project when you save the key file ([Adapty docs](https://adapty.io/docs/enable-real-time-developer-notifications-rtdn.md)). A topic can have many subscriptions, and each one receives every message ([Google Cloud](https://docs.cloud.google.com/pubsub/docs/subscriber)). Add a second push subscription that points at FullRevenue, and Adapty keeps receiving everything. Google asks you to set up notifications per app ([Google](https://developer.android.com/google/play/billing/getting-ready#configure-rtdn)).

FullRevenue stores each notification, forwards the raw body with a 10 second timeout, and never lets forwarding delay its answer to Apple or Google. Forwarding was verified with a test URL and has not been run against Adapty's own endpoint, so send a test notification and check Adapty's event feed before you rely on it. Adapty says that without server notifications it runs with a limited feature set, so a broken forward degrades its data ([Adapty docs](https://adapty.io/docs/migrate-to-adapty-from-another-solutions.md)).

## How do you run both side by side?<a class="h-anchor" href="#how-do-you-run-both-side-by-side" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-run-both-side-by-side}

Run them in parallel for at least one full billing cycle of your longest plan, and keep acting on Adapty's webhooks until you switch. The full recipe is in the [dual-run guide](https://up.vocostar.com/docs/migrate/dual-run); the steps for Adapty are these:

1. Turn on **Track new purchases from server-to-server notifications** for each store app in FullRevenue, so purchases made on old app versions appear.
2. Create a FullRevenue webhook that points at an endpoint that only logs. FullRevenue sends RevenueCat's payload, `{ "api_version": "1.0", "event": { ... } }`, so deduplicate on `event.id` ([webhooks](https://up.vocostar.com/docs/guides/webhooks)).
3. Do not point FullRevenue's webhook at the handler Adapty already feeds. Your backend would count every purchase twice.
4. Compare. For ten known customers, check that their entitlements and expiry dates match in both dashboards. Adapty's events such as `subscription_started` and `trial_started` ([Adapty event feed](https://adapty.io/docs/event-feed.md)) have RevenueCat-shaped equivalents such as `INITIAL_PURCHASE`, `RENEWAL`, `CANCELLATION` and `EXPIRATION` in FullRevenue.
5. Cut over when the old versions are a small share of active users. Create the real webhooks in FullRevenue, remove the forward, and switch Adapty off.

The [cutover checklist](https://up.vocostar.com/docs/migrate/cutover-checklist) lists the last steps.

## What does Adapty do that FullRevenue does not?<a class="h-anchor" href="#what-does-adapty-do-that-fullrevenue-does-not" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-adapty-do-that-fullrevenue-does-not}

Adapty is a hosted growth suite and FullRevenue is an open-source backend, so each is stronger in different places.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Area</th>
<th>Adapty</th>
<th>FullRevenue</th>
</tr>
</thead>
<tbody>
<tr>
<td>Compliance</td>
<td>SOC 2 Type II attestation, available under NDA (<a href="https://adapty.io/security-and-compliance/">Adapty</a>)</td>
<td>No SOC 2 report yet</td>
</tr>
<tr>
<td>Source code</td>
<td>SDKs on GitHub (MIT), hosted backend</td>
<td>Server and dashboard open source (AGPL-3.0)</td>
</tr>
<tr>
<td>Client SDK</td>
<td>Adapty's own SDKs</td>
<td>The FullRevenue SDK, built from RevenueCat's open-source SDK (MIT)</td>
</tr>
<tr>
<td>Paywalls and A/B tests</td>
<td>Flow and paywall builder with A/B testing and segmentation (<a href="https://adapty.io/pricing/">Adapty pricing</a>)</td>
<td>Ten paywall templates, a visual editor, audiences and two-offering experiments</td>
</tr>
<tr>
<td>Add-ons</td>
<td>Refund Saver, Ads Manager, Mail and attribution are priced separately</td>
<td>Refund Control and win-back are included</td>
</tr>
</tbody>
</table></div>

The [FullRevenue vs Adapty comparison](https://up.vocostar.com/compare/fullrevenue-vs-adapty) has the full table with sources. If you need SOC 2 Type II or deeper paywall experiments today, stay on Adapty.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. Create a free project and add your store credentials ([connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app)).
2. Rebuild products, entitlements and offerings, and build a paywall from a [template](https://up.vocostar.com/docs/guides/paywalls) if you want one.
3. Ship the app update with the FullRevenue SDK and `syncPurchases()`.
4. Route notifications through FullRevenue, forward to Adapty, and compare for a cycle.
5. Cut over and watch the [charts](https://up.vocostar.com/features/charts).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. The [subscription revenue calculator](https://up.vocostar.com/tools/subscription-revenue-calculator) helps you model your own numbers.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can FullRevenue import my Adapty data?<a class="h-anchor" href="#can-fullrevenue-import-my-adapty-data" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-fullrevenue-import-my-adapty-data}

No. FullRevenue's importer reads RevenueCat projects only. For Adapty you recreate products and offerings, swap the SDK and let active subscribers re-sync from store receipts. Export your Adapty analytics as CSV first if you want a record of old reports.

### Will my active subscribers lose access?<a class="h-anchor" href="#will-my-active-subscribers-lose-access" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#will-my-active-subscribers-lose-access}

Not if both systems stay on until old app versions fade out. Apple and Google keep sending renewals to the URLs on file, FullRevenue forwards them to Adapty, and each customer's access turns on in FullRevenue when the updated app posts their receipt.

### Can I use the same user ids?<a class="h-anchor" href="#can-i-use-the-same-user-ids" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-use-the-same-user-ids}

Yes. Call `Purchases.logIn` with the id you gave Adapty as `customerUserId`. Purchases belong to the customer, so history follows the id.

### Do I have to rewrite my paywalls?<a class="h-anchor" href="#do-i-have-to-rewrite-my-paywalls" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-have-to-rewrite-my-paywalls}

If they are Adapty-built, yes. Rebuild them from a FullRevenue template or keep your own screen and read offerings from the SDK. FullRevenue's paywalls are native screens the FullRevenue SDK renders without an app release.

### Which SDK does my app use after Adapty?<a class="h-anchor" href="#which-sdk-does-my-app-use-after-adapty" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-sdk-does-my-app-use-after-adapty}

The FullRevenue SDK. It is published for every platform (2026-10-02), calls FullRevenue by default and needs no RevenueCat account. FullRevenue implements the API the RevenueCat SDKs call, so the stock RevenueCat SDK also works if you set its proxy URL to FullRevenue.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
