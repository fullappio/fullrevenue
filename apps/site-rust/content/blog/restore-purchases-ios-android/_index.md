+++
title = "Restore purchases on iOS and Android: what App Review wants"
description = "1 asks for a restore mechanism. sync, why Google Play has no restore button, restorePurchases vs syncPurchases, who owns a restored purchase, and how to test it."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "restore-purchases-ios-android"
path = "/blog/restore-purchases-ios-android"
active_nav = "/blog"
og_type = "article"
image = "og/blog/restore-purchases-ios-android.png"
image_width = 1200
image_height = 630
image_alt = "Restore purchases on iOS and Android: what App Review wants"
modified = "2026-11-23"
+++


# Restore purchases on iOS and Android: what App Review wants {#restore-purchases-on-ios-and-android-what-app-review-wants}

Apple's App Review Guidelines ask every app with restorable in-app purchases to have a restore mechanism, and in practice that means a **Restore purchases** button on your paywall or settings screen. With StoreKit 2, the button calls `AppStore.sync()`, which Apple says to call only after an explicit user action because it asks the user to sign in. On launch you read `Transaction.currentEntitlements` instead, which needs no restore at all. Google Play has no restore step: your app calls `queryPurchasesAsync` when it starts or resumes, and every purchase must be acknowledged within three days. With the RevenueCat SDK, the button calls `restorePurchases()` and silent checks call `syncPurchases()`.

This post covers what each store expects, the SDK calls, who owns a purchase that a second account restores, and how to test it. Every Apple, Google and RevenueCat fact links its source and was checked in October 2026.

![Two lanes: on iOS a Restore button calls AppStore.sync, on Android queryPurchasesAsync runs on start and resume, and both end at one server that decides who owns the purchase](/blog/assets/restore-purchases-ios-android/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Apple requires a restore mechanism.** Guideline 3.1.1 says to "make sure you have a restore mechanism for any restorable in-app purchases" ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.1)).
- **On iOS, call `AppStore.sync()` only from a button.** It shows a sign-in prompt ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync%28%29)).
- **On launch, read `Transaction.currentEntitlements`.** Reinstalls and new devices get all transactions automatically ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync%28%29)).
- **On Android, query purchases on start and resume.** Acknowledge each purchase within three days, or Google refunds it ([Android Developers](https://developer.android.com/google/play/billing/integrate)).
- **With the RevenueCat SDK,** `restorePurchases()` is for the button and `syncPurchases()` is for silent calls ([RevenueCat](https://www.revenuecat.com/docs/getting-started/restoring-purchases)).
- **Decide who owns a restored purchase.** When a second account restores the same store purchase, your server's transfer rule decides who keeps access.

## What does Apple App Review require?<a class="h-anchor" href="#what-does-apple-app-review-require" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-apple-app-review-require}

Guideline 3.1.1 is short on this point. It says "you should make sure you have a restore mechanism for any restorable in-app purchases" ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.1)). Restorable purchases are subscriptions and non-consumables. Consumables, such as a pack of credits, are not restorable from the store, so you keep their balance on your own server.

Apple's StoreKit documentation says the same thing in code terms: include some mechanism, "such as a Restore Purchases button", to let users restore their purchases ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync%28%29)). Put the button where a returning customer looks for it:

1. **On the paywall**, next to the buy buttons. A customer who reinstalls the app often sees the paywall first.
2. **In settings or the account screen**, so they can find it later.

## How does restore work with StoreKit 2?<a class="h-anchor" href="#how-does-restore-work-with-storekit-2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-restore-work-with-storekit-2}

StoreKit 2 keeps the device up to date by itself. Apple's documentation for `AppStore.sync()` says "in regular operations, there's no need to call" it, because StoreKit keeps transactions and subscription status current. When users reinstall or move to a new device, the app "automatically has all transactions available to it upon initial launch" ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync%28%29)).

So the launch path and the button path are different:

- **On app launch, read `Transaction.currentEntitlements`.** It lists the latest transaction for each active subscription and non-consumable, and leaves out refunded or revoked products ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)).
- **While the app runs, listen to `Transaction.updates`.** It delivers renewals, Ask to Buy approvals, offer code redemptions and purchases from other devices ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).
- **When the customer taps Restore purchases, call `AppStore.sync()`.** It forces a fetch from the App Store and "displays a system prompt that asks users to authenticate" ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync%28%29)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> StoreKit</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> refreshEntitlements</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> -></span><span style="color:var(--code-type)"> Set</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">></span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    var</span><span style="color:var(--code-fg)"> owned </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-type)"> Set</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">>()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Transaction.currentEntitlements </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> transaction</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            owned.</span><span style="color:var(--code-function)">insert</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transaction.productID</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-fg)"> owned</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Only from the Restore purchases button:</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> restoreTapped</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    do</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> AppStore.</span><span style="color:var(--code-function)">sync</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // The customer cancelled the sign-in, or the network failed.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> owned </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-function)"> refreshEntitlements</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // Update your UI from `owned`.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Never call `AppStore.sync()` on launch. Apple says to call it "only in response to an explicit user action", and a sign-in prompt that appears by itself confuses customers and reviewers alike.

## How does restore work on Google Play?<a class="h-anchor" href="#how-does-restore-work-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-restore-work-on-google-play}

Google Play has no restore call. The Play Billing Library returns the purchases the signed-in Google account owns, and your app asks for them. Google's integration guide says to call `queryPurchasesAsync()` when the billing client connects, which it recommends doing when the app launches or comes to the foreground. Google gives two reasons: a purchase can succeed while the device loses network, and "a user may buy an item on one device and then expect to see the item when they switch devices" ([Android Developers](https://developer.android.com/google/play/billing/integrate)). The same guide says to call it in `onResume()` for purchases that finished while the app was not running.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">override</span><span style="color:var(--code-keyword)"> fun</span><span style="color:var(--code-function)"> onResume</span><span style="color:var(--code-fg)">() {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    super</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">onResume</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    val</span><span style="color:var(--code-fg)"> params </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> QueryPurchasesParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">setProductType</span><span style="color:var(--code-fg)">(BillingClient.ProductType.SUBS)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    billingClient.</span><span style="color:var(--code-function)">queryPurchasesAsync</span><span style="color:var(--code-fg)">(params) { billingResult, purchases </span><span style="color:var(--code-keyword)">-></span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-fg)"> (billingResult.responseCode </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-fg)"> BillingClient.BillingResponseCode.OK) {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">            // Send each purchase token to your server, which verifies it,</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">            // grants access and acknowledges it if needed.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

**The three-day rule.** After you grant access, the purchase must be acknowledged "within three days so that the purchase isn't automatically refunded and entitlement revoked" ([Android Developers](https://developer.android.com/google/play/billing/integrate)). A purchase that only lives on the device is at risk if the customer never reopens the app. Acknowledging it from a server removes that risk.

You can still show a **Restore purchases** button on Android. It is harmless and helps customers who switch between platforms, but Google's guide does not require one.

## restorePurchases or syncPurchases in the RevenueCat SDK?<a class="h-anchor" href="#restorepurchases-or-syncpurchases-in-the-revenuecat-sdk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#restorepurchases-or-syncpurchases-in-the-revenuecat-sdk}

The RevenueCat SDK wraps both stores and sends every purchase to a backend. It has two calls that look alike:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Call</th>
<th>Use it for</th>
<th>What the customer sees</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>restorePurchases()</code></td>
<td>The <strong>Restore purchases</strong> button</td>
<td>On iOS it "may cause OS level sign-in prompts to appear"</td>
</tr>
<tr>
<td><code>syncPurchases()</code></td>
<td>Silent calls, for example once after a migration</td>
<td>Nothing; it "will not cause OS level sign-in prompts to appear"</td>
</tr>
</tbody>
</table></div>

Both quotes are from RevenueCat's restore guide, which says `restorePurchases` "should not be triggered programmatically" ([RevenueCat](https://www.revenuecat.com/docs/getting-started/restoring-purchases)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// The Restore purchases button</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> customerInfo.entitlements</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]?</span><span style="color:var(--code-fg)">.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Once, silently, after you move an existing app to a new backend</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> synced </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">syncPurchases</span><span style="color:var(--code-punct)">()</span></span></code></pre></div>

On Android, the backend reads each restored or synced purchase from the Play Developer API. FullRevenue also acknowledges it there, within Google's three-day limit, so a purchase is safe even if the customer never reopens the app ([Google Play guide](/docs/guides/google-play)).

## Who owns a restored purchase?<a class="h-anchor" href="#who-owns-a-restored-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-owns-a-restored-purchase}

A restore can surprise you. Say Alice buys Pro on her iPhone while signed in to your app as `alice`. Later her partner signs in as `bob` on the same iPhone and taps **Restore purchases**. The App Store purchase belongs to the Apple account on the device, not to your user. Your server must decide whether Pro moves to `bob`, stays with `alice`, or both keep it.

RevenueCat calls this restore behavior and offers four options; the default for new projects transfers the purchase to the user who restored it ([RevenueCat](https://www.revenuecat.com/docs/projects/restore-behavior)). FullRevenue uses the same four values in its `transfer_behavior` project setting ([customers and app user IDs](/docs/concepts/customers-and-app-user-ids)):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th><code>transfer_behavior</code></th>
<th>What happens when <code>bob</code> restores Alice's purchase</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>transfer</code> (default)</td>
<td>Pro moves to <code>bob</code>. FullRevenue sends a <code>TRANSFER</code> webhook</td>
</tr>
<tr>
<td><code>transfer_if_no_active</code></td>
<td>Pro moves only if <code>alice</code> has no active subscription. Otherwise the restore fails with code 7102</td>
</tr>
<tr>
<td><code>keep</code></td>
<td>Pro stays with <code>alice</code>. The restore fails with code 7102, "receipt already in use"</td>
</tr>
<tr>
<td><code>share</code></td>
<td>The two customers are merged, so both IDs have Pro</td>
</tr>
</tbody>
</table></div>

Two cases never depend on the setting. If the current owner is anonymous, it is merged into the customer who restored. If the customer restoring is anonymous and the owner has a real ID, the anonymous ID joins the owner, as if they had logged in. Store notifications never move a purchase; only a receipt posted from a device does.

Pick the rule by how your app treats accounts:

- **One person, one device, accounts optional:** keep `transfer`. Restores always work.
- **Accounts that must not share Pro,** such as a business seat: use `transfer_if_no_active` or `keep`, and show a clear message on code 7102: "This purchase belongs to another account. Sign in with that account to use it."
- **Your own database grants access too:** listen for the `TRANSFER` webhook and move access from the `transferred_from` IDs to the `transferred_to` IDs ([restore guide](/docs/help/restore-purchases)).

## How do I test restore?<a class="h-anchor" href="#how-do-i-test-restore" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-test-restore}

Test each path once before you submit.

1. **iOS sandbox.** Buy with a sandbox account, delete the app, reinstall it and launch. The entitlement should be active before you tap anything, because `currentEntitlements` returns it. Then tap **Restore purchases** and check that the sign-in prompt appears only then.
2. **Android test track.** Buy as a license tester, clear the app's data or install on a second device with the same Google account, and open the app. The purchase should appear from `queryPurchasesAsync` on start.
3. **A second account.** Sign in as a second user on the same device and restore. Check that the result matches your transfer rule and that your webhook receives `TRANSFER` when the purchase moves.
4. **No store at all.** FullRevenue's Test Store runs purchases in debug builds without a store account. The `TRANSFER` webhook example in our restore guide was captured from a Test Store run ([Test Store](/docs/guides/test-store)).

Our [sandbox testing guide](/blog/sandbox-testing-in-app-purchases) shows the store screens for sandbox accounts and license testers.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source server that works with the RevenueCat SDK. Your `restorePurchases()` and `syncPurchases()` code stays the same; the SDK's proxy URL points at FullRevenue. What you get:

- Receipts from restores verified with the [App Store](https://up.vocostar.com/stores/app-store) and [Google Play](https://up.vocostar.com/stores/google-play), and Google purchases acknowledged on the server.
- The four transfer rules in **Project settings**, with a separate rule for sandbox purchases.
- `TRANSFER` events on [webhooks](https://up.vocostar.com/features/webhooks) and integrations, with RevenueCat's field names.
- A [Customer Center](https://up.vocostar.com/features/customer-center) configuration for the SDK's self-service screens.

No real App Store or Google Play purchase has run end to end against FullRevenue yet. Store paths are tested against Apple's and Google's formats with mocked stores, so run your sandbox tests before launch. Compare the cost on the [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and the [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator), or see [pricing](https://up.vocostar.com/pricing).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Will Apple reject my app without a Restore purchases button?<a class="h-anchor" href="#will-apple-reject-my-app-without-a-restore-purchases-button" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#will-apple-reject-my-app-without-a-restore-purchases-button}

Guideline 3.1.1 asks for a restore mechanism for restorable in-app purchases ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.1)), and Apple's StoreKit docs name a Restore Purchases button as the example ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync%28%29)). Adding the button is the safe choice for any app that sells subscriptions or non-consumables.

### Should I restore purchases automatically on launch?<a class="h-anchor" href="#should-i-restore-purchases-automatically-on-launch" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-restore-purchases-automatically-on-launch}

No. On iOS, read `Transaction.currentEntitlements`, or let the RevenueCat SDK fetch customer info. Call `AppStore.sync()` or `restorePurchases()` only from a button, because both can show a sign-in prompt ([RevenueCat](https://www.revenuecat.com/docs/getting-started/restoring-purchases)).

### Does Android need a restore button?<a class="h-anchor" href="#does-android-need-a-restore-button" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-android-need-a-restore-button}

Google's guide does not ask for one. It asks you to call `queryPurchasesAsync()` when the app starts or resumes ([Android Developers](https://developer.android.com/google/play/billing/integrate)). A button does no harm and keeps your UI the same on both platforms.

### Why does restore say the receipt is already in use?<a class="h-anchor" href="#why-does-restore-say-the-receipt-is-already-in-use" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-does-restore-say-the-receipt-is-already-in-use}

The purchase belongs to another account in your app, and your transfer rule is `keep`, or `transfer_if_no_active` while the owner's subscription is active. Ask the customer to sign in with the account that bought, or switch the rule to `transfer` ([restore guide](/docs/help/restore-purchases)).

### Can consumables be restored?<a class="h-anchor" href="#can-consumables-be-restored" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-consumables-be-restored}

Not from the store. Apple's `currentEntitlements` leaves consumables out ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)), so keep credit balances on your server. FullRevenue's in-app currencies do that per customer.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
