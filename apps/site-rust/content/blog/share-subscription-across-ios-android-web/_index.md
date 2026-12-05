+++
title = "How to share one subscription across iOS, Android and the web"
description = "Give each customer one account ID, attach every store's product to one entitlement, and check the entitlement before you sell."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "share-subscription-across-ios-android-web"
path = "/blog/share-subscription-across-ios-android-web"
active_nav = "/blog"
og_type = "article"
image = "og/blog/share-subscription-across-ios-android-web.png"
image_width = 1200
image_height = 630
image_alt = "How to share one subscription across iOS, Android and the web"
modified = "2026-11-23"
+++


# How to share one subscription across iOS, Android and the web {#how-to-share-one-subscription-across-ios-android-and-the-web}

To share one subscription across iOS, Android and the web, give every customer one account ID from your own sign-in, call `logIn` with that ID on every platform, and attach the App Store, Google Play and web products to one entitlement. Your app then checks the entitlement, not the store. Apple's guideline 3.1.3(b) lets customers use a subscription they bought on another platform or your website, as long as you also sell it as an in-app purchase in the iOS app. Google Play lets a signed-in customer use content they paid for somewhere else. Before you show a paywall, check whether the customer already has the entitlement from another store, so nobody pays twice.

This post walks through the account ID, the entitlement, what each store's rules allow, how to stop double billing, and where the "Manage subscription" button should point. Every Apple, Google and RevenueCat fact links its source and was checked in October 2026.

![One customer account with an App Store, a Google Play and a web subscription all unlocking the same pro entitlement](/blog/assets/share-subscription-across-ios-android-web/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **One account ID.** Call `logIn` with your own user ID after sign-in. RevenueCat's docs say anonymous IDs cannot share subscriptions across platforms ([RevenueCat](https://www.revenuecat.com/docs/customers/identifying-customers)).
- **One entitlement.** Attach `pro_monthly` (App Store), `pro:monthly` (Google Play) and the web product to the same `pro` entitlement.
- **Apple allows it.** Guideline 3.1.3(b) allows access to subscriptions bought on other platforms, if the iOS app also sells them as in-app purchases ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.3b)).
- **Google allows it.** Google says a user "could log in when the app opens and access content paid for somewhere else" ([Google Play](https://support.google.com/googleplay/android-developer/answer/10281818)).
- **No double billing.** The stores cannot see each other, so your app must hide the buy buttons when the entitlement is already active from another store.
- **Manage in the right place.** A subscription can only be cancelled in the store that bills it, so the button must open that store's page.

## What does "one subscription on every platform" mean?<a class="h-anchor" href="#what-does-one-subscription-on-every-platform-mean" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-one-subscription-on-every-platform-mean}

It means one person pays once and gets Pro everywhere they sign in. The purchase still happens in one store: Apple bills an iPhone purchase, Google bills an Android purchase, and Stripe bills a web purchase. None of the three knows about the others. A server ties them together with two records:

1. **A customer** with your user ID. Every purchase the customer makes, in any store, is stored on that customer.
2. **An entitlement** such as `pro`. Each store's product is attached to it, so a purchase in any store makes `pro` active.

Your app asks one question on every platform: "Is `pro` active for this customer?" It never asks "Did this person buy on the App Store?" That is the whole design. The rest of this post is the code and the rules around it.

## Step 1: use one account ID everywhere<a class="h-anchor" href="#step-1-use-one-account-id-everywhere" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-use-one-account-id-everywhere}

Without your own ID, the SDK creates an anonymous ID such as `$RCAnonymousID:4f2c...` and keeps it on that one device. RevenueCat's docs say a user logged in with the same app user ID on different platforms "will be considered the same user" and can use what they bought on any platform ([RevenueCat](https://www.revenuecat.com/docs/customers/identifying-customers)). Anonymous IDs cannot do that.

So call `logIn` right after your own sign-in succeeds, with the same ID on every platform. Use your database's user ID. RevenueCat recommends against email addresses, hard-coded strings and guessable values ([RevenueCat](https://www.revenuecat.com/docs/customers/identifying-customers)), because the ID appears in dashboards, webhooks and logs.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// iOS: after your sign-in succeeds</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">customerInfo, _</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">logIn</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">user.id</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> customerInfo.entitlements</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]?</span><span style="color:var(--code-fg)">.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Android: after your sign-in succeeds</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases.sharedInstance.</span><span style="color:var(--code-function)">awaitLogIn</span><span style="color:var(--code-fg)">(user.id)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> result.customerInfo.entitlements[</span><span style="color:var(--code-string)">"pro"</span><span style="color:var(--code-fg)">]?.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="ts"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Web (purchases-js): pass the same ID when you configure</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> purchases </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">({</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  apiKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">test_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  appUserId</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> user</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  httpConfig</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> proxyURL</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  flags</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> collectAnalyticsEvents</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">});</span></span></code></pre></div>

If a customer bought while still anonymous and then signs in, `logIn` moves that purchase to their account. FullRevenue's exact merge rules are in [customers and app user IDs](/docs/concepts/customers-and-app-user-ids).

## Step 2: attach every store's product to one entitlement<a class="h-anchor" href="#step-2-attach-every-stores-product-to-one-entitlement" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-attach-every-stores-product-to-one-entitlement}

Create the plan in each store, then connect the products in one place:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store</th>
<th>Product ID example</th>
<th>Attached to</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td><code>pro_monthly</code></td>
<td><code>pro</code></td>
</tr>
<tr>
<td>Google Play</td>
<td><code>pro:monthly</code> (subscription and base plan)</td>
<td><code>pro</code></td>
</tr>
<tr>
<td>Web (your Stripe account)</td>
<td><code>pro_monthly_web</code></td>
<td><code>pro</code></td>
</tr>
</tbody>
</table></div>

Put the App Store and Google Play products in one package of your `default` offering, so one paywall configuration serves both apps. The web product goes in a web offering that a [purchase link](/docs/guides/purchase-links) or [funnel](/docs/guides/funnels) sells. See [products and entitlements](/docs/concepts/products-and-entitlements) and [offerings and packages](/docs/concepts/offerings-and-packages).

## What does Apple allow?<a class="h-anchor" href="#what-does-apple-allow" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-apple-allow}

Apple allows access to subscriptions bought elsewhere, with one condition. Guideline 3.1.3(b), Multiplatform Services, says apps that work across platforms "may allow users to access content, subscriptions, or features they have acquired in your app on other platforms or your web site", "provided those items are also available as in-app purchases within the app" ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.3b)).

In practice that gives you three rules for the iOS app:

1. **Sell Pro in the iOS app too.** If a customer can buy Pro on the web, the iOS app must also offer Pro as an in-app purchase.
2. **Unlock Pro for anyone who has it.** A customer who signs in with a web or Android subscription gets Pro on iPhone with no extra step.
3. **Be careful with links to your web checkout.** Guideline 3.1.3 says apps in that section cannot encourage users, within the app, to use a purchasing method other than in-app purchase, except on the United States storefront and in the cases Apple lists ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.3)). Our post on [web checkout for iOS apps](/blog/web-checkout-for-ios-apps-stripe) covers the US rules.

Apple's subscription guideline adds one more expectation: an auto-renewable subscription must "be available across all of the user's devices" ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.2a)). One account ID and one entitlement give you that.

## What does Google Play allow?<a class="h-anchor" href="#what-does-google-play-allow" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-google-play-allow}

Google requires its billing system for in-app purchases of digital goods and subscriptions, and apps "may not lead users to a payment method other than Google Play's billing system", except under the sections and programs the policy lists ([Google Play Payments policy](https://support.google.com/googleplay/android-developer/answer/9858738)).

Using a subscription bought elsewhere is allowed. Google's policy FAQ says an app can be consumption-only "even if it is part of a paid service", and that "a user could log in when the app opens and access content paid for somewhere else" ([Google Play](https://support.google.com/googleplay/android-developer/answer/10281818)). The same FAQ says Google does not require the same features or prices across platforms, and that you may email customers about offers outside the app.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Question</th>
<th>App Store</th>
<th>Google Play</th>
</tr>
</thead>
<tbody>
<tr>
<td>Can a customer use a subscription bought on another platform?</td>
<td>Yes, under 3.1.3(b)</td>
<td>Yes, a signed-in user can access content paid for elsewhere</td>
</tr>
<tr>
<td>Must the app also sell it in-app?</td>
<td>Yes, if it is for sale elsewhere</td>
<td>No, consumption-only apps are allowed, but any in-app sale must use Play billing</td>
</tr>
<tr>
<td>Can the app link to your web checkout?</td>
<td>Only on the US storefront or under Apple's listed cases</td>
<td>Only through Google's programs in eligible regions, such as the EEA and the US</td>
</tr>
</tbody>
</table></div>

## How do you avoid double billing?<a class="h-anchor" href="#how-do-you-avoid-double-billing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-avoid-double-billing}

The stores cannot see each other. If a customer already pays you through Stripe and opens the iOS paywall, Apple will happily sell them a second subscription. Your app is the only place that can prevent it.

Check the entitlement before you show buy buttons. If `pro` is active and came from a different store than the one this app sells through, show a message instead of a paywall. Each active entitlement records the store that unlocked it, in the `store` property ([purchases_flutter reference](https://pub.dev/documentation/purchases_flutter/latest/models_entitlement_info_wrapper/EntitlementInfo-class.html); the native SDKs have the same field).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> info </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">customerInfo</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">if</span><span style="color:var(--code-keyword)"> let</span><span style="color:var(--code-fg)"> pro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> info.entitlements</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-fg)">, pro.isActive </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    switch</span><span style="color:var(--code-fg)"> pro.store </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    case</span><span style="color:var(--code-fg)"> .appStore, .macAppStore</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        showManageButton</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-comment);font-style:italic">              // they pay through Apple</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    case</span><span style="color:var(--code-fg)"> .playStore</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        showMessage</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">You subscribe on Google Play. Manage it on your Android device.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    case</span><span style="color:var(--code-fg)"> .stripe</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        showMessage</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">You subscribe on our website. Manage it in your account there.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    default</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        showMessage</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">You already have Pro.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> else</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    showPaywall</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Three more habits help:

- **Ask customers to sign in before they buy** on every platform, so every purchase lands on a known account. A purchase made while anonymous is still safe, because `logIn` moves it later.
- **Pass the user ID to your web checkout.** A FullRevenue purchase link with `?app_user_id=` records the purchase on that customer at once ([purchase links](/docs/guides/purchase-links)).
- **Watch for two active subscriptions.** If a customer ends up with two, only they can cancel the one billed by Apple or Google, in that store. Send them to the right page with the button below.

## Where should the "Manage subscription" button go?<a class="h-anchor" href="#where-should-the-manage-subscription-button-go" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-should-the-manage-subscription-button-go}

To the store that bills the customer, because only that store can cancel or change the plan.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store that bills</th>
<th>Where to send the customer</th>
<th>Source</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td><code>AppStore.showManageSubscriptions(in:)</code>, which shows the same sheet as the App Store app's subscription settings</td>
<td><a href="https://developer.apple.com/documentation/storekit/appstore/showmanagesubscriptions%28in:%29">Apple</a></td>
</tr>
<tr>
<td>Google Play</td>
<td><code>https://play.google.com/store/account/subscriptions?sku=&lt;productId&gt;&amp;package=&lt;package&gt;</code></td>
<td><a href="https://developer.android.com/google/play/billing/subscriptions">Android Developers</a></td>
</tr>
<tr>
<td>Stripe (web)</td>
<td>Your Stripe customer portal, where customers update payment methods and cancel</td>
<td><a href="https://docs.stripe.com/customer-management">Stripe</a></td>
</tr>
</tbody>
</table></div>

RevenueCat's SDK exposes a `managementURL` on customer info that points to the store of the active subscription, and is null when there is none ([RevenueCat](https://www.revenuecat.com/docs/customers/customer-info)). **With FullRevenue, the SDK's `managementURL` is always null today** ([API reference](/docs/api/sdk-endpoints)). Build the link from the entitlement's `store` as in the code above, or ask your server: FullRevenue's REST API returns the App Store or Google Play page for any subscription at `GET /v2/projects/{project_id}/subscriptions/{subscription_id}/authenticated_management_url` ([REST API](/docs/api/rest-v2)).

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source server that works with the RevenueCat SDK, so the code above runs unchanged once the SDK's proxy URL points at FullRevenue. What it gives a cross-platform app:

- One customer record with purchases from the [App Store](https://up.vocostar.com/stores/app-store), [Google Play](https://up.vocostar.com/stores/google-play) and [Stripe](https://up.vocostar.com/stores/stripe), unlocking one entitlement.
- [Web checkout](https://up.vocostar.com/features/web-billing) and [purchase links](https://up.vocostar.com/features/purchase-links) on your own Stripe account, with `?app_user_id=` for signed-in buyers and [redemption links](/docs/guides/redemption-links) for anonymous ones.
- [Webhooks](https://up.vocostar.com/features/webhooks) with RevenueCat's event names, so your own backend hears about every store.
- A `TRANSFER` event when a purchase moves between accounts, under the [restore rules](/blog/restore-purchases-ios-android) you choose.

The limits: the stock web SDK buys only with Test Store keys against FullRevenue, so real web payments go through FullRevenue's hosted Stripe checkout ([web SDK guide](/docs/sdks/web)). A real App Store sandbox purchase has run end to end against FullRevenue (2026-10-02), but Google Play has not yet, so test each store in its sandbox before you launch. The [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and the [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) show the cost side by side, and [pricing](https://up.vocostar.com/pricing) has the plans.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can a user who subscribed on Android use the subscription on iPhone?<a class="h-anchor" href="#can-a-user-who-subscribed-on-android-use-the-subscription-on-iphone" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-a-user-who-subscribed-on-android-use-the-subscription-on-iphone}

Yes. Apple's guideline 3.1.3(b) allows access to subscriptions bought on other platforms, as long as the iOS app also sells the subscription as an in-app purchase ([Apple](https://developer.apple.com/app-store/review/guidelines/#3.1.3b)). The customer signs in, your app calls `logIn`, and the `pro` entitlement is active.

### Do I need my own login system to share a subscription?<a class="h-anchor" href="#do-i-need-my-own-login-system-to-share-a-subscription" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-my-own-login-system-to-share-a-subscription}

Yes. The share works through one account ID that the customer proves on every device, which means some sign-in. It can be email, Sign in with Apple, Google or a magic link. Anonymous IDs stay on one device ([RevenueCat](https://www.revenuecat.com/docs/customers/identifying-customers)).

### Can I sell only on the web and unlock the Android app?<a class="h-anchor" href="#can-i-sell-only-on-the-web-and-unlock-the-android-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-sell-only-on-the-web-and-unlock-the-android-app}

Google's FAQ allows consumption-only apps where users "access content paid for somewhere else" ([Google Play](https://support.google.com/googleplay/android-developer/answer/10281818)). Any purchase inside the Android app must still use Google Play billing, and the app may not point users to your web checkout outside Google's programs.

### What happens if a customer pays on two platforms?<a class="h-anchor" href="#what-happens-if-a-customer-pays-on-two-platforms" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-if-a-customer-pays-on-two-platforms}

Both stores bill them, and the entitlement simply stays active. Show the subscription's store on your account screen, and send the customer to that store to cancel the one they do not want. Checking the entitlement before the paywall prevents most cases.

### Does the price have to be the same on every platform?<a class="h-anchor" href="#does-the-price-have-to-be-the-same-on-every-platform" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-the-price-have-to-be-the-same-on-every-platform}

No for Google: its FAQ says it does not require parity across platforms ([Google Play](https://support.google.com/googleplay/android-developer/answer/10281818)). Apple's 3.1.3(b) asks only that the items are also available as in-app purchases. Many apps charge less on the web, where the store fee does not apply.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
