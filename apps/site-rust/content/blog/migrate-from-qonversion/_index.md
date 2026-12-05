+++
title = "Migrate from Qonversion to an open-source backend (FullRevenue)"
description = "Move an app from Qonversion to FullRevenue: swap the SDK, rebuild the catalog, re-sync active subscribers from receipts and run both backends side by side."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "migrate-from-qonversion"
path = "/blog/migrate-from-qonversion"
active_nav = "/blog"
og_type = "article"
image = "og/blog/migrate-from-qonversion.png"
image_width = 1200
image_height = 630
image_alt = "Migrate from Qonversion to an open-source backend (FullRevenue)"
modified = "2026-11-23"
+++


# Migrate from Qonversion to an open-source backend (FullRevenue) {#migrate-from-qonversion-to-an-open-source-backend-fullrevenue}

The move from Qonversion to FullRevenue is an SDK swap with a side-by-side run. You rebuild the catalog in FullRevenue, replace the Qonversion SDK with the FullRevenue SDK, forward store notifications to Qonversion while old app versions remain, and let active subscribers re-sync when the updated app posts their store receipts. FullRevenue's importer reads RevenueCat projects only, so it cannot read a Qonversion project.

This post covers the order of work, what Qonversion's own migration guide teaches you in reverse, and the checks that keep entitlements correct. Facts about Qonversion come from its public pricing page and docs, checked in October 2026.

![Four steps to leave Qonversion: rebuild the catalog, swap the SDK, run both backends, cut over](/blog/assets/migrate-from-qonversion/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Rebuild, then re-sync.** Create products, entitlements and offerings in FullRevenue, ship the updated app, and each customer's purchases arrive as the app posts their receipts.
- **One URL to move.** Qonversion gives you one App Store notification URL per project, version 2, and the same endpoint takes sandbox traffic ([Qonversion docs](https://documentation.qonversion.io/docs/ios-s2s-notifications.md)). Replace it in App Store Connect with FullRevenue's, and forward to Qonversion's during the overlap.
- **Store credentials are required.** Qonversion's guide for moving in says no store credentials are needed, only receipt data ([Qonversion docs](https://documentation.qonversion.io/docs/migrating-subscriptions.md)). FullRevenue verifies purchases itself, so it needs your App Store in-app purchase key and a Google Play service account.
- **Both bills end at once.** Qonversion is free up to $7K of monthly tracked revenue, then 0.8% of all of it ([Qonversion pricing](https://qonversion.io/pricing)). FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month.
- **Keep Qonversion's exports.** Raw data export and an export API let you save history before you switch it off.

## What does Qonversion's own migration guide teach us?<a class="h-anchor" href="#what-does-qonversions-own-migration-guide-teach-us" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-qonversions-own-migration-guide-teach-us}

Qonversion's guide for moving in uses two tracks. The client track installs its SDK and calls `syncHistoricalData()` so that active users are recovered when they open the app. The server track hands Qonversion files with receipts, purchase tokens and Stripe ids, and Qonversion then grants entitlements right after the app launches ([Qonversion docs](https://documentation.qonversion.io/docs/migrating-subscriptions.md)).

FullRevenue has the same two tracks with different names.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Track</th>
<th>In Qonversion's guide</th>
<th>In FullRevenue</th>
</tr>
</thead>
<tbody>
<tr>
<td>Client</td>
<td>Install the SDK, call <code>syncHistoricalData()</code></td>
<td>Install the FullRevenue SDK, call <code>syncPurchases()</code> once</td>
</tr>
<tr>
<td>Server</td>
<td>Send receipt files to Qonversion support</td>
<td>Add store credentials, so FullRevenue verifies receipts and Google purchase tokens itself</td>
</tr>
<tr>
<td>Result</td>
<td>Entitlements granted on app launch</td>
<td>Entitlements granted when the app posts the receipt</td>
</tr>
</tbody>
</table></div>

The difference is who does the server work. With Qonversion you hand files to its team. With FullRevenue you give the server your store credentials once, and it reads purchases from Apple and Google directly.

## What to rebuild by hand<a class="h-anchor" href="#what-to-rebuild-by-hand" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-to-rebuild-by-hand}

FullRevenue has no Qonversion reader, so the catalog is yours to recreate. It is a small job for most apps.

1. **Products** stay in App Store Connect and Google Play. Keep the same product ids.
2. **Entitlements.** Create the same ones in FullRevenue and attach the same products ([products and entitlements](https://up.vocostar.com/docs/concepts/products-and-entitlements)).
3. **Offerings and packages.** Qonversion groups products in offerings too. Recreate them under **Product catalog** ([offerings and packages](https://up.vocostar.com/docs/concepts/offerings-and-packages)).
4. **Paywalls.** Qonversion has a no-code paywall builder ([Qonversion docs](https://documentation.qonversion.io/docs/no-codes.md)). Rebuild from a [FullRevenue template](https://up.vocostar.com/docs/guides/paywalls), or keep your own screen.
5. **Webhooks and integrations.** Create them in FullRevenue at cutover.
6. **Restore behavior.** Qonversion lets an entitlement transfer or copy to another user on restore ([Qonversion docs](https://documentation.qonversion.io/docs/transferring.md)). In FullRevenue the project's `transfer_behavior` decides who owns a restored purchase: `transfer`, `transfer_if_no_active`, `keep` or `share` ([how it works](https://up.vocostar.com/docs/concepts/customers-and-app-user-ids#who-owns-a-restored-purchase)). Pick the one that matches what Qonversion did for you.

![Qonversion terms next to their FullRevenue equivalents: identify and logIn, entitlements, restore behavior, webhooks, exports](/blog/assets/migrate-from-qonversion/mapping.svg)

## How do you swap the SDK?<a class="h-anchor" href="#how-do-you-swap-the-sdk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-swap-the-sdk}

Replace Qonversion's calls with the FullRevenue SDK. It is published for every platform (2026-10-02), and on FullRevenue Cloud it needs only your app's key. The [SDK guides](https://up.vocostar.com/docs/sdks) give the install line for each platform.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Before: Qonversion</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Qonversion.</span><span style="color:var(--code-function)">shared</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">product</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-comment);font-style:italic"> /* ... */</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Qonversion.</span><span style="color:var(--code-function)">shared</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">restore</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> entitlements, error </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-comment);font-style:italic"> /* ... */</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// After: the FullRevenue SDK (import RevenueCat)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">package</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-keyword)"> package</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-punct)">()</span></span></code></pre></div>

Qonversion's method names are from its [purchase docs](https://documentation.qonversion.io/docs/making-purchases.md). The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account. If you self-host, set `Purchases.proxyURL` to your server before `configure` and turn entitlement verification off, as the [iOS guide](https://up.vocostar.com/docs/sdks/ios) shows.

**Identity.** Qonversion's `identify("your_custom_user_id")` links accounts across devices and stores, and it asks you to call `logout()` when the user signs out ([Qonversion docs](https://documentation.qonversion.io/docs/user-identifiers.md)). The FullRevenue SDK's equivalents are `Purchases.logIn` and `Purchases.logOut`. Pass the same id you passed to `identify`, and purchases follow the customer ([customers and app user ids](https://up.vocostar.com/docs/concepts/customers-and-app-user-ids)).

**Sync once.** Call `syncPurchases()` on the first launch after the update. It sends the device's store purchases to FullRevenue, so active subscribers keep access without any imported history.

## How do you move store notifications?<a class="h-anchor" href="#how-do-you-move-store-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-move-store-notifications}

Point both App Store URLs at FullRevenue, and forward the raw body to Qonversion for as long as old app versions run. Apple holds up to two server URLs per app, one for production and one for sandbox ([Apple](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/enter-server-urls-for-app-store-server-notifications)). With one system in front, the other needs forwarding.

1. Copy the notification URL from the app page in FullRevenue.
2. Copy Qonversion's App Store URL from its Project Settings (Stores, Apple App Store).
3. Paste Qonversion's URL in FullRevenue's **Forward notifications** field.
4. In App Store Connect, set the production and sandbox URLs to FullRevenue's, version 2.

For Google Play, Qonversion creates the Pub/Sub topic when you click Connect to Google, and gives you the topic id to paste into Play Console ([Qonversion docs](https://documentation.qonversion.io/docs/google-developer-notifications.md)). A Pub/Sub topic can carry many subscriptions, and each receives every message ([Google Cloud](https://docs.cloud.google.com/pubsub/docs/subscriber)). Check in Google Cloud Console which project owns the topic. If it is yours, add a second push subscription for FullRevenue. If it is not, point Play Console at FullRevenue and set the Google forwarding URL to Qonversion's.

FullRevenue stores each notification and forwards the exact body with a 10 second timeout, which never delays its answer to Apple or Google. Forwarding was verified with a test URL and has not been run against Qonversion's endpoint, so send a test notification and confirm it appears in Qonversion before you rely on it ([dual-run guide](https://up.vocostar.com/docs/migrate/dual-run)).

## How do you run both backends side by side?<a class="h-anchor" href="#how-do-you-run-both-backends-side-by-side" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-run-both-backends-side-by-side}

Run both for at least one full billing cycle of your longest plan. Keep acting on Qonversion's webhooks until the switch.

1. Turn on **Track new purchases from server-to-server notifications** in FullRevenue, so purchases made on old app versions appear there.
2. Create a FullRevenue webhook pointing at an endpoint that only logs. FullRevenue sends RevenueCat's payload, `{ "api_version": "1.0", "event": { ... } }`, and you can deduplicate on `event.id` ([webhooks](https://up.vocostar.com/docs/guides/webhooks)).
3. Do not point FullRevenue's webhook at the handler Qonversion feeds, or every purchase is counted twice.
4. Compare. Qonversion's webhook carries an entitlements snapshot, an `event_name` and retries up to five times over about 24 hours ([Qonversion docs](https://documentation.qonversion.io/docs/webhooks.md)). FullRevenue's carries `event.type` and `entitlement_ids`. For ten known customers, check that entitlements and expiry dates match.
5. When old versions are a small share of active users, create the real webhooks in FullRevenue, remove the forward, and switch Qonversion off ([cutover checklist](https://up.vocostar.com/docs/migrate/cutover-checklist)).

## How do you save your Qonversion history?<a class="h-anchor" href="#how-do-you-save-your-qonversion-history" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-save-your-qonversion-history}

FullRevenue does not read Qonversion's export, but you should keep it. Qonversion's raw data export has 30 or more fields, including transaction details, user ids, device data and acquisition fields, and you can download it or have the link emailed ([Qonversion docs](https://documentation.qonversion.io/docs/raw-data-reports.md)). An asynchronous export endpoint does the same by API with a secret key ([Qonversion API](https://documentation.qonversion.io/api-reference/exports/create-export-async.md)), and a list-purchases endpoint returns one user's purchases ([Qonversion API](https://documentation.qonversion.io/api-reference/purchases/list-purchases-for-a-user.md)). Store the files next to your finance records. FullRevenue's charts start on the day it receives data.

## What does Qonversion do that FullRevenue does not?<a class="h-anchor" href="#what-does-qonversion-do-that-fullrevenue-does-not" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-qonversion-do-that-fullrevenue-does-not}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Area</th>
<th>Qonversion</th>
<th>FullRevenue</th>
</tr>
</thead>
<tbody>
<tr>
<td>Pricing shape</td>
<td>One Pro plan: free to $7K, then 0.8% of all tracked revenue, every feature included (<a href="https://qonversion.io/pricing">pricing</a>)</td>
<td>Pro: $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month</td>
</tr>
<tr>
<td>Source code</td>
<td>SDKs are MIT on GitHub (<a href="https://github.com/qonversion/qonversion-ios-sdk">GitHub</a>), backend hosted</td>
<td>Server and dashboard are open source (AGPL-3.0)</td>
</tr>
<tr>
<td>Web payments</td>
<td>Stripe and Paddle (<a href="https://documentation.qonversion.io/docs/initiate-purchase-paddle.md">Qonversion docs</a>)</td>
<td>Stripe, through hosted checkout and funnels</td>
</tr>
<tr>
<td>Support</td>
<td>24/7 support on the standard plan (<a href="https://qonversion.io/pricing">pricing</a>)</td>
<td>GitHub and email, free for everyone</td>
</tr>
</tbody>
</table></div>

See the [FullRevenue vs Qonversion comparison](https://up.vocostar.com/compare/fullrevenue-vs-qonversion) for the full table. If you need Paddle, stay on Qonversion for now.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. Create a free project and add your store credentials ([connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app)).
2. Recreate entitlements, products and offerings.
3. Ship the update with the FullRevenue SDK, `logIn` and `syncPurchases()`.
4. Move the Apple URLs to FullRevenue and forward to Qonversion.
5. Compare for a cycle, then cut over.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. The [subscription revenue calculator](https://up.vocostar.com/tools/subscription-revenue-calculator) helps you model your own numbers.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can FullRevenue import a Qonversion project?<a class="h-anchor" href="#can-fullrevenue-import-a-qonversion-project" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-fullrevenue-import-a-qonversion-project}

No. The importer reads RevenueCat projects only. For Qonversion you recreate the catalog, swap the SDK and let subscribers re-sync from their store receipts. Export your Qonversion data first to keep your history.

### Do I need to send receipts to FullRevenue?<a class="h-anchor" href="#do-i-need-to-send-receipts-to-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-to-send-receipts-to-fullrevenue}

No file handoff is needed. You add your App Store in-app purchase key and Google Play service account, and the updated app posts each customer's receipt on first launch. FullRevenue verifies it with Apple or Google.

### What replaces Qonversion's identify call?<a class="h-anchor" href="#what-replaces-qonversions-identify-call" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-replaces-qonversions-identify-call}

`Purchases.logIn` in the FullRevenue SDK. Pass the same custom user id you gave `identify`, and call `Purchases.logOut` where you called Qonversion's `logout`.

### Will users lose premium access during the move?<a class="h-anchor" href="#will-users-lose-premium-access-during-the-move" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#will-users-lose-premium-access-during-the-move}

Not if both backends stay on until old app versions fade out. Apple and Google keep sending renewals to the URLs on file, FullRevenue forwards them to Qonversion, and each customer's entitlement turns on in FullRevenue when their updated app posts the receipt.

### Is Qonversion cheaper than FullRevenue?<a class="h-anchor" href="#is-qonversion-cheaper-than-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-qonversion-cheaper-than-fullrevenue}

For revenue under $7K a month both are free. Above it, Qonversion charges 0.8% of all tracked revenue, while FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month and then charges 0.5% of revenue above $10,000, never more than $999 a month.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
