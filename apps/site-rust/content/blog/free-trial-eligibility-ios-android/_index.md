+++
title = "How to check free trial eligibility on iOS and Android | FullRevenue"
description = "Show &quot;Start free trial&quot; only to users who can get it: Apple's one-trial-per-group rule, Google Play offers, StoreKit 2 and RevenueCat SDK code, and button text."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "free-trial-eligibility-ios-android"
path = "/blog/free-trial-eligibility-ios-android"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How to check free trial eligibility on iOS and Android {#how-to-check-free-trial-eligibility-on-ios-and-android}

On iOS, ask StoreKit 2: `product.subscription?.isEligibleForIntroOffer` is `true` only when the user can still get an introductory offer in that subscription group. On Android, Google Play does the check for you, because `subscriptionOfferDetails` lists only the offers the user is eligible for. With the RevenueCat SDK, call `checkTrialOrIntroductoryPriceEligibility` on iOS and read `subscriptionOptions` on Android. Show "Start free trial" only on a clear yes.

This post covers each store's rule, the code, the button text and sandbox tests. Every Apple, Google and RevenueCat fact links its source and was checked in October 2026.

![A decision path: check eligibility, then show "Start free trial" with the trial terms to eligible users and the plain price to everyone else](/blog/assets/free-trial-eligibility-ios-android/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Apple** gives each customer one introductory offer per [subscription group](https://up.vocostar.com/glossary/subscription-group). Existing subscribers never qualify, even when they switch plans ([Apple](https://developer.apple.com/documentation/storekit/implementing-introductory-offers-in-your-app)).
- **StoreKit 2** answers with `Product.SubscriptionInfo.isEligibleForIntroOffer`, available since iOS 15 ([Apple](https://developer.apple.com/documentation/storekit/product/subscriptioninfo/iseligibleforintrooffer)).
- **Google Play** returns only the offers a user is eligible for, and offers a base plan to anyone who picks a stale offer ([Android Developers](https://developer.android.com/google/play/billing/integrate)).
- **The RevenueCat SDK** returns one of four statuses on iOS. On Android it always returns unknown, so you read the product's subscription options instead ([pub.dev](https://pub.dev/documentation/purchases_flutter/latest/purchases_flutter/Purchases/checkTrialOrIntroductoryPriceEligibility.html)).
- **When in doubt, show the regular price.** A paywall that promises a trial the user will not get misleads them, and Apple removes apps that trick users into a subscription ([App Review Guidelines 3.1.2](https://developer.apple.com/app-store/review/guidelines/)).

## Who gets a free trial on the App Store?<a class="h-anchor" href="#who-gets-a-free-trial-on-the-app-store" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-gets-a-free-trial-on-the-app-store}

Apple ties the trial to the subscription group. A customer who has used an introductory offer on any product in a group cannot get another one in that group ([Apple](https://developer.apple.com/documentation/storekit/implementing-introductory-offers-in-your-app)). A free trial is one of three kinds of [introductory offer](https://up.vocostar.com/glossary/introductory-offer), next to "pay as you go" and "pay up front", so the same rule covers all three.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Customer</th>
<th>Eligible for the intro offer?</th>
</tr>
</thead>
<tbody>
<tr>
<td>Never subscribed to the group</td>
<td>Yes, always</td>
</tr>
<tr>
<td>Subscribed before, has lapsed, never used an intro offer in the group</td>
<td>Yes</td>
</tr>
<tr>
<td>Subscribed before and used an intro offer in the group</td>
<td>No</td>
</tr>
<tr>
<td>Subscribes now and upgrades, downgrades or crossgrades</td>
<td>No, even if they never used an intro offer</td>
</tr>
</tbody>
</table></div>

So a monthly subscriber should not see "7 days free" on a yearly plan in the same group. To reach lapsed users who already had their trial, use a [promotional offer](/blog/ios-promotional-offers-signature) or a [win-back offer](https://up.vocostar.com/glossary/win-back-offer) instead.

## How do you check eligibility with StoreKit 2?<a class="h-anchor" href="#how-do-you-check-eligibility-with-storekit-2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-check-eligibility-with-storekit-2}

Read the `isEligibleForIntroOffer` property. Apple describes it as `true` when the customer can get an intro offer on this subscription or any other in the same group. Apple also warns that it can be `true` when you never set up an intro offer, so check that an offer exists as well ([Apple](https://developer.apple.com/documentation/storekit/product/subscriptioninfo/iseligibleforintrooffer)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> StoreKit</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">/// Returns the free trial to show, or nil when the paywall should show the plain price.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> freeTrialToShow</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">for</span><span style="color:var(--code-fg)"> product: Product</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> -></span><span style="color:var(--code-fg)"> Product.SubscriptionOffer</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    guard</span><span style="color:var(--code-keyword)"> let</span><span style="color:var(--code-fg)"> subscription </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> product.subscription,</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">          let</span><span style="color:var(--code-fg)"> intro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> subscription.introductoryOffer,  </span><span style="color:var(--code-comment);font-style:italic">// nil when no intro offer is set up</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">          intro.paymentMode </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-fg)"> .freeTrial </span><span style="color:var(--code-keyword)">else</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-constant)"> nil</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // true only if the user has not used an intro offer in this group.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> subscription.isEligibleForIntroOffer </span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)"> intro </span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> nil</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

If you only know the group ID, the static `Product.SubscriptionInfo.isEligibleForIntroOffer(for:)` answers for the whole group ([Apple](https://developer.apple.com/documentation/storekit/product/subscriptioninfo/iseligibleforintrooffer(for:))). Both APIs are async, so check once when the paywall loads.

## Who gets a free trial on Google Play?<a class="h-anchor" href="#who-gets-a-free-trial-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-gets-a-free-trial-on-google-play}

On Google Play you set the rule per offer. A trial usually uses "new customer acquisition", which means the user never had this subscription, or never had any subscription in the app, depending on the option you pick. "Developer determined" means your app decides, and such an offer cannot be bought outside your app ([Google Play Console Help](https://support.google.com/googleplay/android-developer/answer/12154973)). Our [base plans and offers guide](/blog/google-play-base-plans-and-offers) covers the third type, upgrade, and how offers map to iOS.

You do not compute eligibility yourself. `queryProductDetailsAsync` returns up to 50 offers per subscription that the user is eligible for ([Android Developers](https://developer.android.com/google/play/billing/integrate)). So if a free trial offer is in the list, the user can get it.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// productDetails comes from queryProductDetailsAsync. Play lists only eligible offers.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> offers </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> productDetails.subscriptionOfferDetails.</span><span style="color:var(--code-function)">orEmpty</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> trial </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offers.</span><span style="color:var(--code-function)">firstOrNull</span><span style="color:var(--code-fg)"> { offer </span><span style="color:var(--code-keyword)">-></span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    offer.offerId </span><span style="color:var(--code-punct)">!=</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-comment);font-style:italic"> // null means the plain base plan</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        offer.pricingPhases.pricingPhaseList.</span><span style="color:var(--code-function)">firstOrNull</span><span style="color:var(--code-fg)">()?.priceAmountMicros </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> 0L</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> basePlan </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offers.</span><span style="color:var(--code-function)">first</span><span style="color:var(--code-fg)"> { it.offerId </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-fg)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> chosen </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> trial ?: basePlan </span><span style="color:var(--code-comment);font-style:italic">// buy with chosen.offerToken</span></span></code></pre></div>

`getOfferId` returns null for a regular base plan ([reference](https://developer.android.com/reference/com/android/billingclient/api/ProductDetails.SubscriptionOfferDetails)). A free phase has a price of 0 micros, and each phase also gives you its formatted price, billing period and cycle count ([reference](https://developer.android.com/reference/com/android/billingclient/api/ProductDetails.PricingPhase)).

A developer-determined offer is in the list too, because Play cannot judge your rule. Filter it out by tag unless your logic says the user qualifies.

## How does the RevenueCat SDK report eligibility?<a class="h-anchor" href="#how-does-the-revenuecat-sdk-report-eligibility" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-the-revenuecat-sdk-report-eligibility}

`checkTrialOrIntroductoryPriceEligibility` takes product IDs and returns a status for each one ([pub.dev](https://pub.dev/documentation/purchases_flutter/latest/purchases_flutter/Purchases/checkTrialOrIntroductoryPriceEligibility.html)). The iOS SDK names the same method `checkTrialOrIntroDiscountEligibility`.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Status</th>
<th>Meaning</th>
<th>What the paywall shows</th>
</tr>
</thead>
<tbody>
<tr>
<td>Eligible</td>
<td>The user can get the trial or intro price</td>
<td>The trial or intro terms</td>
</tr>
<tr>
<td>Ineligible</td>
<td>The user cannot get it</td>
<td>The regular price</td>
</tr>
<tr>
<td>No intro offer exists</td>
<td>The product has no trial or intro price</td>
<td>The regular price</td>
</tr>
<tr>
<td>Unknown</td>
<td>The SDK could not decide</td>
<td>The regular price</td>
</tr>
</tbody>
</table></div>

The statuses come from the [Flutter enum](https://pub.dev/documentation/purchases_flutter/latest/purchases_flutter/IntroEligibilityStatus.html). The SDK's own note says to show the regular price on unknown ([purchases-ios source](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Purchasing/Purchases/PurchasesType.swift)).

Where the answer comes from depends on the platform:

- **iOS with StoreKit 2**, the SDK default, checks on the device with `isEligibleForIntroOffer` ([TrialOrIntroPriceEligibilityChecker.swift](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Purchasing/TrialOrIntroPriceEligibilityChecker.swift), [StoreKitVersion.swift](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Misc/StoreKitVersion.swift)).
- **iOS with StoreKit 1** reads the receipt on the device, then asks the backend about any product it could not decide ([TrialOrIntroPriceEligibilityChecker.swift](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Purchasing/TrialOrIntroPriceEligibilityChecker.swift)).
- **Android** always returns unknown. RevenueCat's docs say to use `subscriptionOptions` there, because it holds only the offers the customer is eligible for ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers)).

In Flutter, one function covers both stores:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Dart</span><button type="button" class="copy" aria-label="Copy Dart code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="dart"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'dart:io'</span><span style="color:var(--code-keyword)"> show</span><span style="color:var(--code-fg)"> Platform</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'package:purchases_flutter/purchases_flutter.dart'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-type)">bool</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">canStartFreeTrial</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-type)">StoreProduct</span><span style="color:var(--code-fg)"> product) </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  if</span><span style="color:var(--code-fg)"> (</span><span style="color:var(--code-type)">Platform</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">isAndroid) {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // Google Play only lists offers this user is eligible for.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    final</span><span style="color:var(--code-fg)"> options </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> product</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">subscriptionOptions </span><span style="color:var(--code-punct)">??</span><span style="color:var(--code-fg)"> []</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-fg)"> options</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">any</span><span style="color:var(--code-fg)">((o) </span><span style="color:var(--code-punct)">=></span><span style="color:var(--code-fg)"> o</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">freePhase </span><span style="color:var(--code-punct)">!=</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-fg)">)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  if</span><span style="color:var(--code-fg)"> (product</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">introductoryPrice </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-fg)">) </span><span style="color:var(--code-keyword)">return</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">checkTrialOrIntroductoryPriceEligibility</span><span style="color:var(--code-fg)">([product</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">identifier])</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-fg)"> result[product</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">identifier]</span><span style="color:var(--code-punct)">?.</span><span style="color:var(--code-fg)">status </span><span style="color:var(--code-punct)">==</span></span>&#10;<span class="line"><span style="color:var(--code-type)">      IntroEligibilityStatus</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">introEligibilityStatusEligible</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

`subscriptionOptions` and `freePhase` are Google Play only fields on `StoreProduct` and `SubscriptionOption` ([StoreProduct](https://pub.dev/documentation/purchases_flutter/latest/models_store_product_wrapper/StoreProduct-class.html), [SubscriptionOption](https://pub.dev/documentation/purchases_flutter/latest/models_subscription_option_wrapper/SubscriptionOption-class.html)). On Android, buying the package lets the SDK pick the longest free trial the user is eligible for. Tag a developer-determined offer `rc-ignore-offer` if it must never be picked that way ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers)).

## What should the button and price say?<a class="h-anchor" href="#what-should-the-button-and-price-say" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-should-the-button-and-price-say}

The button and the line under the price must match what the store will charge. Apple asks you to describe clearly what the user gets for the price before they subscribe ([guideline 3.1.2(c)](https://developer.apple.com/app-store/review/guidelines/)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Case</th>
<th>Button</th>
<th>Price line</th>
</tr>
</thead>
<tbody>
<tr>
<td>Eligible for a free trial</td>
<td>Start free trial</td>
<td>7 days free, then $59.99 a year</td>
</tr>
<tr>
<td>Eligible for an intro price</td>
<td>Subscribe</td>
<td>$1.99 for the first month, then $9.99 a month</td>
</tr>
<tr>
<td>Ineligible, unknown or no offer</td>
<td>Subscribe</td>
<td>$59.99 a year</td>
</tr>
</tbody>
</table></div>

A few rules keep the text honest:

1. **Build the text from the store's data.** Take the trial length and price from the offer, not from a typed string.
2. **Put the price after the trial in the same line.** Users should see what they pay when the trial ends.
3. **Check each plan on its own.** On a two-plan paywall, the yearly plan may have a trial while the monthly plan does not.
4. **Do not add a trial switch.** Show the trial as part of a plan. Our post on the [free trial toggle rejection](/blog/apple-free-trial-toggle-rejection) explains why.

For eligible users, a [trial timeline paywall](/blog/free-trial-timeline-paywall) shows what happens on each day of the trial.

## How do you test eligibility in the sandbox?<a class="h-anchor" href="#how-do-you-test-eligibility-in-the-sandbox" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-test-eligibility-in-the-sandbox}

Each store lets you reset a test user, so you can test the eligible case again.

- **Apple sandbox.** Clear the Sandbox Apple Account's purchase history in App Store Connect, or on the device under Settings, Developer. Then sign out and back in to clear the cache. After that, the account is eligible for introductory offers again ([Apple](https://developer.apple.com/documentation/storekit/testing-in-app-purchases-with-sandbox)).
- **Google Play.** A license tester can use the Play Billing Lab option "Test free trial or introductory offer" to take a trial again and again. Google also asks you to test with a normal account now and then ([Android Developers](https://developer.android.com/google/play/billing/test)).

Test the ineligible case too: after a trial, the paywall should show the regular price. Our [sandbox testing guide](/blog/sandbox-testing-in-app-purchases) walks through each test setup.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source server that speaks the RevenueCat SDK's API. You keep the stock SDK and change its proxy URL, so the code above does not change. Here is how eligibility works with it:

- **StoreKit 2 on iOS.** The SDK checks eligibility on the device and does not ask the server. This is the SDK's default, so most apps need nothing more.
- **StoreKit 1 on iOS.** FullRevenue implements the SDK's `intro_eligibility` endpoint, but it answers `null` for every product. The SDK reads that as unknown, and the paywall should show the regular price ([what differs](/docs/migrate/what-differs)). If you still run StoreKit 1 and want trial text, switch the SDK to StoreKit 2.
- **Google Play.** The SDK reads eligible offers from Play on the device, as shown above.

[FullRevenue paywalls](https://up.vocostar.com/features/paywalls) handle the text for you. In the editor, a text component holds a second, intro-offer text, and the preview has a switch to show the paywall as an eligible or an ineligible customer would see it. Texts can use device-filled variables such as `{{ product.offer_period_with_unit }}` and `{{ product.price_per_period }}` ([paywalls guide](/docs/guides/paywalls)). The **Trial timeline** template starts you with a trial explainer.

A real App Store sandbox purchase has run end to end against FullRevenue (2026-10-02), but Google Play has not yet, so test each store in its sandbox before launch. RevenueCat is free up to $2,500 in monthly tracked revenue, then 1% ([RevenueCat](https://www.revenuecat.com/pricing)), and the [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) works out your bill. See the [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and [pricing](https://up.vocostar.com/pricing).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can a user get a second free trial on iOS?<a class="h-anchor" href="#can-a-user-get-a-second-free-trial-on-ios" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-a-user-get-a-second-free-trial-on-ios}

Not in the same subscription group. Apple allows one introductory offer per group per customer ([Apple](https://developer.apple.com/documentation/storekit/implementing-introductory-offers-in-your-app)). To give returning users a deal, use a promotional offer, which needs a [server signature](/blog/ios-promotional-offers-signature).

### Why does checkTrialOrIntroductoryPriceEligibility always return unknown on Android?<a class="h-anchor" href="#why-does-checktrialorintroductorypriceeligibility-always-return-unknown-on-android" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-does-checktrialorintroductorypriceeligibility-always-return-unknown-on-android}

The RevenueCat SDK documents it as iOS only, and Android always returns unknown ([pub.dev](https://pub.dev/documentation/purchases_flutter/latest/purchases_flutter/Purchases/checkTrialOrIntroductoryPriceEligibility.html)). On Android, Play already filters the offers, so check `subscriptionOptions` for a free phase.

### Is isEligibleForIntroOffer only available on iOS 17?<a class="h-anchor" href="#is-iseligibleforintrooffer-only-available-on-ios-17" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-iseligibleforintrooffer-only-available-on-ios-17}

No. Both the property and the `isEligibleForIntroOffer(for:)` method list iOS 15.0 as their first version ([Apple](https://developer.apple.com/documentation/storekit/product/subscriptioninfo/iseligibleforintrooffer)).

### What happens if a user taps an offer they cannot get on Google Play?<a class="h-anchor" href="#what-happens-if-a-user-taps-an-offer-they-cannot-get-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-if-a-user-taps-an-offer-they-cannot-get-on-google-play}

Play tells them they are not eligible and lets them buy the base plan instead ([Android Developers](https://developer.android.com/google/play/billing/integrate)). Load product details when the paywall opens, so it shows current offers.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
