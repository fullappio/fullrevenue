+++
title = "Subscription upgrades and downgrades: iOS levels, Play proration"
description = "How subscription upgrades, downgrades and crossgrades work: iOS subscription groups and levels, Google Play replacement modes, proration, code and events."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "subscription-upgrades-downgrades"
path = "/blog/subscription-upgrades-downgrades"
active_nav = "/blog"
og_type = "article"
image = "og/blog/subscription-upgrades-downgrades.png"
image_width = 1200
image_height = 630
image_alt = "Subscription upgrades and downgrades: iOS levels, Play proration"
modified = "2026-11-23"
+++


# Subscription upgrades and downgrades: iOS levels, Play proration {#subscription-upgrades-and-downgrades-ios-levels-play-proration}

On iOS you do not write code to upgrade or downgrade a subscriber. You put your products in one subscription group, rank them by level, and Apple decides what happens. A higher level starts now with a prorated refund, a lower level waits for the next renewal, and an equal level depends on the duration. On Google Play you do write code: you pick a replacement mode that decides when access changes and how the price is prorated.

This post covers both stores, shows the Kotlin and RevenueCat calls for Android, and explains the events your server sees. Sources are Apple, Google and RevenueCat docs, checked in October 2026.

![Two panels: the App Store ranks products by level, so an upgrade starts now, a downgrade at renewal and a crossgrade depends on duration. Google Play uses a replacement mode, such as CHARGE_PRORATED_PRICE for upgrades and DEFERRED for downgrades](/blog/assets/subscription-upgrades-downgrades/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **iOS: levels decide.** Rank products from level 1 (the most access) downward in a subscription group. People can change plans as often as they like ([Apple](https://developer.apple.com/app-store/subscriptions/)).
- **iOS upgrade:** immediate, with a refund of the prorated amount of the old plan (same source).
- **iOS downgrade:** the current plan runs to the next renewal date, then renews at the lower level and price (same source).
- **iOS crossgrade:** same level. If both plans have the same duration, the new one starts now, and if durations differ, it starts at the next renewal (same source).
- **Android: you choose a replacement mode.** The modes are `WITH_TIME_PRORATION`, `CHARGE_PRORATED_PRICE`, `CHARGE_FULL_PRICE`, `WITHOUT_PRORATION`, `DEFERRED` and `KEEP_EXISTING` ([Android Developers](https://developer.android.com/google/play/billing/subscriptions)).
- **Only the customer changes a plan.** The stores do not let a developer upgrade or downgrade a subscription for a customer ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/managing-subscriptions)).

## How do subscription groups and levels work on iOS?<a class="h-anchor" href="#how-do-subscription-groups-and-levels-work-on-ios" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-subscription-groups-and-levels-work-on-ios}

A subscription group holds products with different levels, prices and durations. A customer can have one active subscription per group. Apple recommends one group for most apps, because two groups bill separately and a customer could pay twice. A group can hold up to 100 subscriptions ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/offer-auto-renewable-subscriptions)).

To set levels in App Store Connect, open the group, click **Edit Order**, and drag products so the one with the most access is on top. You can put several products at the same level, such as a monthly and an annual version of Pro. Moving between them is then a crossgrade, and it does not change the days of paid service that earn the 85% proceeds rate after a year ([Apple](https://developer.apple.com/app-store/subscriptions/)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Change</th>
<th>When it happens</th>
<th>What the customer pays</th>
</tr>
</thead>
<tbody>
<tr>
<td>Upgrade (higher level)</td>
<td>Immediately</td>
<td>Refund of the old plan's prorated amount, then the new plan</td>
</tr>
<tr>
<td>Downgrade (lower level)</td>
<td>At the next renewal date</td>
<td>The lower price from then on</td>
</tr>
<tr>
<td>Crossgrade, same duration</td>
<td>Immediately</td>
<td>The new plan's price, starting now</td>
</tr>
<tr>
<td>Crossgrade, different duration</td>
<td>At the next renewal date</td>
<td>New price from then on</td>
</tr>
</tbody>
</table></div>

Source: [Apple](https://developer.apple.com/app-store/subscriptions/). If you want an upgrade to give instant access, rank the new product higher.

Your app does not run any purchase code for a plan change. The customer buys the other product in the usual way, and Apple applies the rule. To let people manage plans without leaving your app, call the `showManageSubscriptions(in:)` method ([Apple](https://developer.apple.com/app-store/subscriptions/)). RevenueCat adds one quirk: if a customer upgrades during an introductory period such as a free trial, Apple keeps the introductory offer active, so two products in the group can be active at once ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/managing-subscriptions)).

Offers follow the same ranking. Existing subscribers can redeem an [offer code](/blog/ios-subscription-offer-codes) only if it upgrades them or keeps them at their level ([Apple](https://developer.apple.com/app-store/subscriptions/)). A [promotional offer](/blog/ios-promotional-offers-signature) can promote an upgrade at a special price ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-promotional-offers-for-auto-renewable-subscriptions)).

## How do replacement modes work on Google Play?<a class="h-anchor" href="#how-do-replacement-modes-work-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-replacement-modes-work-on-google-play}

When a user changes plan, you tell Google Play how to treat the unused value of the current period and when the change takes effect. The mode names and meanings below are from Google's [subscriptions guide](https://developer.android.com/google/play/billing/subscriptions).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Replacement mode</th>
<th>New plan starts</th>
<th>What is charged</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>WITH_TIME_PRORATION</code></td>
<td>Immediately</td>
<td>No extra charge now. The remaining time is credited and pushes the next bill date forward. This is the default</td>
</tr>
<tr>
<td><code>CHARGE_PRORATED_PRICE</code></td>
<td>Immediately</td>
<td>The price difference for the rest of the period, same billing date. Upgrades only, where the price per unit of time rises</td>
</tr>
<tr>
<td><code>CHARGE_FULL_PRICE</code></td>
<td>Immediately</td>
<td>The full new price now. The old plan's remaining value is carried over</td>
</tr>
<tr>
<td><code>WITHOUT_PRORATION</code></td>
<td>Immediately</td>
<td>The new price at the next renewal. The billing cycle stays the same</td>
</tr>
<tr>
<td><code>DEFERRED</code></td>
<td>At the next renewal</td>
<td>The new price at the next renewal</td>
</tr>
<tr>
<td><code>KEEP_EXISTING</code></td>
<td>Unchanged</td>
<td>For subscriptions with add-ons: keeps one item's payment schedule</td>
</tr>
</tbody>
</table></div>

You can also set a default in Play Console for switching base plans within the same subscription. It offers "Charge immediately" (like `CHARGE_FULL_PRICE`) or "Charge at the next billing date" (like `WITHOUT_PRORATION`). When you switch to a different subscription, you must pass the mode in code ([Android Developers](https://developer.android.com/google/play/billing/subscriptions)).

### What does one upgrade cost in each mode?<a class="h-anchor" href="#what-does-one-upgrade-cost-in-each-mode" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-one-upgrade-cost-in-each-mode}

Google's example: a customer pays $2 a month for Tier 1 and, on April 15, moves to the $36-a-year Tier 2 plan.

![Table of Google's example upgrade from a $2 monthly plan to a $36 annual plan on April 15, showing when the new plan starts and what is charged for each replacement mode](/blog/assets/subscription-upgrades-downgrades/example-outcomes.svg)

With `WITH_TIME_PRORATION` the $1 left of the month pays for about 10 days, then $36 is charged on April 26. With `CHARGE_PRORATED_PRICE` the customer pays $0.50 now and $36 on May 1. With `WITHOUT_PRORATION` there is no extra charge and $36 is due on May 1. With `DEFERRED`, Tier 1 runs to April 30 and Tier 2 starts on May 1.

### Which mode should I pick?<a class="h-anchor" href="#which-mode-should-i-pick" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-mode-should-i-pick}

Google recommends these ([Android Developers](https://developer.android.com/google/play/billing/subscriptions)):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Scenario</th>
<th>Mode</th>
</tr>
</thead>
<tbody>
<tr>
<td>Upgrade to a more expensive tier</td>
<td><code>CHARGE_PRORATED_PRICE</code></td>
</tr>
<tr>
<td>Downgrade to a less expensive tier</td>
<td><code>DEFERRED</code></td>
</tr>
<tr>
<td>Upgrade during a free trial and keep the trial</td>
<td><code>WITHOUT_PRORATION</code></td>
</tr>
<tr>
<td>Upgrade during a free trial and end the trial</td>
<td><code>CHARGE_PRORATED_PRICE</code></td>
</tr>
</tbody>
</table></div>

Google's own example for moving from a shorter to a longer billing period is `CHARGE_FULL_PRICE`. Restrictions apply: a switch to a prepaid plan allows only `CHARGE_FULL_PRICE`, and a switch between auto-renewing base plans of one subscription allows only `CHARGE_FULL_PRICE` and `WITHOUT_PRORATION`. Any other mode fails the purchase.

## How do I write the Android code?<a class="h-anchor" href="#how-do-i-write-the-android-code" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-write-the-android-code}

Pass the old purchase token and the replacement mode when you launch the billing flow. This is the current approach, `SubscriptionProductReplacementParams`, from Google's guide. The older `SubscriptionUpdateParams.setSubscriptionReplacementMode` is deprecated from Play Billing Library 8.1.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> replacement </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> BillingFlowParams.SubscriptionProductReplacementParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setOldProductId</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"basic"</span><span style="color:var(--code-fg)">) </span><span style="color:var(--code-comment);font-style:italic">// the subscription being replaced</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setReplacementMode</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        BillingFlowParams.SubscriptionProductReplacementParams.ReplacementMode.CHARGE_PRORATED_PRICE</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> productParams </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> BillingFlowParams.ProductDetailsParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setProductDetails</span><span style="color:var(--code-fg)">(premiumDetails)   </span><span style="color:var(--code-comment);font-style:italic">// from queryProductDetails</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setOfferToken</span><span style="color:var(--code-fg)">(premiumOfferToken)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setSubscriptionProductReplacementParams</span><span style="color:var(--code-fg)">(replacement)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> flowParams </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> BillingFlowParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setProductDetailsParamsList</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-function)">listOf</span><span style="color:var(--code-fg)">(productParams))</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setSubscriptionUpdateParams</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        BillingFlowParams.SubscriptionUpdateParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            .</span><span style="color:var(--code-function)">setOldPurchaseToken</span><span style="color:var(--code-fg)">(oldPurchaseToken)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">billingClient.</span><span style="color:var(--code-function)">launchBillingFlow</span><span style="color:var(--code-fg)">(activity, flowParams)</span></span></code></pre></div>

A plan change is a new purchase. Google says to process and acknowledge it as you would any purchase, and to retire the purchase it replaces. With `DEFERRED`, your backend gets `SUBSCRIPTION_PURCHASED` immediately, and the new subscription's start time is set when the old one expires, at which point a `SUBSCRIPTION_RENEWED` notification arrives ([Android Developers](https://developer.android.com/google/play/billing/subscriptions)).

With the RevenueCat SDK, give the old product ID and, if you want one, a mode. RevenueCat's default is `WITHOUT_PRORATION`, and it warns that `DEFERRED` only works when Google server notifications are set up ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/managing-subscriptions)):

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-fg)">Purchases.sharedInstance.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    PurchaseParams.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-function)">requireActivity</span><span style="color:var(--code-fg)">(), pkg)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">oldProductId</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"oldProductId:oldBasePlanId"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">replacementMode</span><span style="color:var(--code-fg)">(StoreReplacementMode.DEFERRED)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">(),</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    object</span><span style="color:var(--code-fg)"> : </span><span style="color:var(--code-type)">PurchaseCallback</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        override</span><span style="color:var(--code-keyword)"> fun</span><span style="color:var(--code-function)"> onCompleted</span><span style="color:var(--code-fg)">(storeTransaction: </span><span style="color:var(--code-type)">StoreTransaction</span><span style="color:var(--code-fg)">, customerInfo: </span><span style="color:var(--code-type)">CustomerInfo</span><span style="color:var(--code-fg)">) {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">            // Check customerInfo.entitlements as usual.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        override</span><span style="color:var(--code-keyword)"> fun</span><span style="color:var(--code-function)"> onError</span><span style="color:var(--code-fg)">(purchasesError: </span><span style="color:var(--code-type)">PurchasesError</span><span style="color:var(--code-fg)">, userCancelled: </span><span style="color:var(--code-type)">Boolean</span><span style="color:var(--code-fg)">) { }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">)</span></span></code></pre></div>

## What does my server see when a plan changes?<a class="h-anchor" href="#what-does-my-server-see-when-a-plan-changes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-my-server-see-when-a-plan-changes}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store</th>
<th>Signal</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td>Notification <code>DID_CHANGE_RENEWAL_PREF</code> with subtype <code>UPGRADE</code> or <code>DOWNGRADE</code>. A customer who reverts a downgrade gets <code>DID_CHANGE_RENEWAL_PREF</code> with no subtype (<a href="https://developer.apple.com/documentation/appstoreservernotifications/notificationtype">Apple</a>)</td>
</tr>
<tr>
<td>Google Play</td>
<td><code>SUBSCRIPTION_PURCHASED</code> for the new plan, and <code>SUBSCRIPTION_RENEWED</code> when a deferred change takes effect (<a href="https://developer.android.com/google/play/billing/subscriptions">Android Developers</a>)</td>
</tr>
<tr>
<td>FullRevenue</td>
<td>A <code>PRODUCT_CHANGE</code> event with <code>new_product_id</code>, and <code>auto_renewal_status: will_change_product</code> while a change is scheduled (<a href="https://up.vocostar.com/docs/concepts/subscriptions-and-events">lifecycle reference</a>)</td>
</tr>
</tbody>
</table></div>

RevenueCat says `PRODUCT_CHANGE` is informative and that the change goes into effect with a later `RENEWAL` event on Apple and Stripe or `INITIAL_PURCHASE` on Google. In the webhook the `product_id` is the product the customer is leaving ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/managing-subscriptions)). FullRevenue uses RevenueCat's event names, so check the order of events in your sandbox before you build billing logic on it.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. Give each tier its own entitlement, for example `basic` and `pro`, and attach the monthly and annual products of a tier to it. See [products and entitlements](https://up.vocostar.com/docs/concepts/products-and-entitlements). A customer who upgrades then gains `pro`, and the same entitlement check works on both stores.
2. Put iOS products in one subscription group and Android plans in one subscription per tier, then add them to an [offering](https://up.vocostar.com/docs/concepts/offerings-and-packages) so one paywall serves both.
3. Connect [App Store](https://up.vocostar.com/docs/guides/app-store) and [Google Play](https://up.vocostar.com/docs/guides/google-play) notifications, so a change made in Settings or the Play Store reaches your server when the store sends it.
4. Add a [webhook](https://up.vocostar.com/docs/guides/webhooks) and handle `PRODUCT_CHANGE`.
5. Watch [MRR movement](https://up.vocostar.com/charts/mrr-movement) to see upgrades and downgrades in revenue terms.

FullRevenue's Test Store has no replacement-mode scenario yet, so test a real plan change in each store's sandbox ([testing guide](/blog/sandbox-testing-in-app-purchases)).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. See also the [Android SDK guide](https://up.vocostar.com/sdks/android) and the [iOS SDK guide](https://up.vocostar.com/sdks/ios).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is a crossgrade?<a class="h-anchor" href="#what-is-a-crossgrade" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-a-crossgrade}

A move between two subscriptions at the same level of a subscription group, such as monthly to annual Pro. With equal durations the new one starts immediately, and with different durations it starts at the next renewal date ([Apple](https://developer.apple.com/app-store/subscriptions/)).

### Can I choose proration for an iOS upgrade?<a class="h-anchor" href="#can-i-choose-proration-for-an-ios-upgrade" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-choose-proration-for-an-ios-upgrade}

No. Apple prorates and refunds an upgrade and starts the downgrade at renewal. You control the outcome by how you rank the products ([Apple](https://developer.apple.com/app-store/subscriptions/)).

### What is the default replacement mode on Google Play?<a class="h-anchor" href="#what-is-the-default-replacement-mode-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-default-replacement-mode-on-google-play}

In the Play Billing Library the default is `WITH_TIME_PRORATION`, and RevenueCat's SDK defaults to `WITHOUT_PRORATION`. Set the mode yourself so the two defaults cannot surprise you ([Android Developers](https://developer.android.com/google/play/billing/subscriptions), [RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/managing-subscriptions)).

### Does a plan change reset the subscriber's one-year count for Apple's 85% rate?<a class="h-anchor" href="#does-a-plan-change-reset-the-subscribers-one-year-count-for-apples-85-rate" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-a-plan-change-reset-the-subscribers-one-year-count-for-apples-85-rate}

No. Upgrades, downgrades and crossgrades inside one subscription group do not affect the one year of paid service ([Apple](https://developer.apple.com/app-store/subscriptions/)).

### Does Amazon support upgrades?<a class="h-anchor" href="#does-amazon-support-upgrades" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-amazon-support-upgrades}

No. RevenueCat's docs say customers must cancel and subscribe to a different product on the Amazon Appstore ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/managing-subscriptions)).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
