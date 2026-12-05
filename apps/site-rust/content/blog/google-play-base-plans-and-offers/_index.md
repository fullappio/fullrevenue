+++
title = "Google Play base plans and offers explained for iOS developers"
description = "A Google Play subscription holds base plans and offers. See how they map to iOS groups, products and offers, how eligibility works, and how to buy one."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "google-play-base-plans-and-offers"
path = "/blog/google-play-base-plans-and-offers"
active_nav = "/blog"
og_type = "article"
image = "og/blog/google-play-base-plans-and-offers.png"
image_width = 1200
image_height = 630
image_alt = "Google Play base plans and offers explained for iOS developers"
modified = "2026-11-23"
+++


# Google Play base plans and offers explained for iOS developers {#google-play-base-plans-and-offers-explained-for-ios-developers}

On Google Play, one subscription holds several base plans, and each base plan can have offers. A base plan sets the billing period, the renewal type and the price. An offer adds a free trial or a discount for customers who meet the eligibility rule you set. In code you do not buy a product ID. You buy a base plan or an offer through an offer token.

If you know iOS, think of the Play subscription as the thing your customer gets access to, a base plan as one of your iOS subscription products (monthly, annual), and an offer as an introductory, promotional or win-back offer. This post gives the full mapping, the rules, and the Kotlin and RevenueCat code. The sources are Google's Play Console and Android developer docs, checked in October 2026.

![Tree: a subscription holds three base plans, and offers hang off the auto-renewing monthly base plan, including a seven-day free trial and a developer-determined win-back](/blog/assets/google-play-base-plans-and-offers/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Three objects.** A subscription is a set of benefits. A base plan defines billing period, renewal type and price. An offer defines a discount for eligible users ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).
- **Many base plans per subscription.** For example monthly auto-renewing, monthly prepaid and annual auto-renewing (same source).
- **Offers only on auto-renewing base plans.** One base plan can have many offers (same source).
- **Three eligibility types.** New customer acquisition, upgrade, and developer determined (same source).
- **Limits.** Up to 250 base plans and offers per subscription, with at most 50 active at once (same source).
- **In code.** Read `ProductDetails.getSubscriptionOfferDetails()`, choose one, and pass its offer token to `launchBillingFlow` ([Android Developers](https://developer.android.com/google/play/billing/integrate)).

## How do Google Play subscriptions map to iOS?<a class="h-anchor" href="#how-do-google-play-subscriptions-map-to-ios" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-google-play-subscriptions-map-to-ios}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>On iOS</th>
<th>On Google Play</th>
</tr>
</thead>
<tbody>
<tr>
<td>Subscription group</td>
<td>One or more subscriptions. Tiers such as basic and premium are separate subscriptions</td>
</tr>
<tr>
<td>Subscription product (monthly, annual)</td>
<td>Base plan of a subscription</td>
</tr>
<tr>
<td>Introductory, promotional, win-back, offer code</td>
<td>Offer on a base plan</td>
</tr>
<tr>
<td>Product ID <code>pro_monthly</code></td>
<td>Subscription ID plus base plan ID, such as <code>pro</code> and <code>monthly</code></td>
</tr>
<tr>
<td>Level (upgrade, downgrade, crossgrade)</td>
<td>Replacement mode when switching. See <a href="/blog/subscription-upgrades-downgrades">upgrades and downgrades</a></td>
</tr>
<tr>
<td>Billing grace period</td>
<td>Grace period, then account hold. See <a href="/blog/billing-grace-period-and-retry">grace period and retry</a></td>
</tr>
</tbody>
</table></div>

Google describes tiers such as 100 GB, 1 TB and 10 TB as separate subscriptions, and billing periods as separate base plans of one subscription ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)). FullRevenue names a Google Play product `subscriptionId:basePlanId`, for example `pro:monthly` ([Google Play setup](https://up.vocostar.com/docs/guides/google-play)).

## What is a base plan?<a class="h-anchor" href="#what-is-a-base-plan" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-a-base-plan}

A base plan is the standard way to buy a subscription. Anyone can buy one. It has these fields, from [Google's help page](https://support.google.com/googleplay/android-developer/answer/12154973):

- **Billing period.** How long the entitlement lasts.
- **Renewal type.** Auto-renewing, prepaid (no automatic renewal, with top-ups) or installments. Installments are available only in Brazil, France, Italy and Spain.
- **Regional availability and price.** You set availability and price for each country or region.
- **Grace period and account hold.** What happens when a renewal payment fails.
- **Base plan and offer changes.** When to charge someone who switches to this base plan or one of its offers.
- **Resubscribe and tags.** A tag is an optional label of up to 20 characters that you can read in the API. You can add up to 20 tags.

You cannot delete subscriptions, base plans or offers, or reuse their IDs. A base plan or offer can be draft, inactive or active, and inactive ones keep serving existing subscribers ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

## What is an offer?<a class="h-anchor" href="#what-is-an-offer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-an-offer}

An offer gives eligible users a lower price or a free period, and it is built from phases. A phase is either a free trial (3 days up to 3 years) or an introductory price. An introductory price can be an absolute amount, a fixed discount or a percentage discount, charged once or for 1 to 52 billing periods. After the last phase, the subscription renews at the base plan price ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

![A seven-day free trial, then one month at 1.99 dollars, then the base plan price of 9.99 dollars a month, as one offer with two phases](/blog/assets/google-play-base-plans-and-offers/offer-phases.svg)

RevenueCat adds that an offer can have up to two pricing phases ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/google-play-offers)).

Offers can only be created for auto-renewing base plans. They default to the base plan's regions, and you can pick a subset.

### Who is eligible for an offer?<a class="h-anchor" href="#who-is-eligible-for-an-offer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-is-eligible-for-an-offer}

Google evaluates two of the three eligibility types for you.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Eligibility</th>
<th>Rule</th>
<th>Who decides</th>
</tr>
</thead>
<tbody>
<tr>
<td>New customer acquisition</td>
<td>The user never had this subscription, or never had any subscription in the app</td>
<td>Google Play</td>
</tr>
<tr>
<td>Upgrade</td>
<td>The user has a subscription you name, and optionally a billing period. You can cap redemptions per user</td>
<td>Google Play</td>
</tr>
<tr>
<td>Developer determined</td>
<td>Your app decides, for example a second-chance trial or a win-back</td>
<td>Your app</td>
</tr>
</tbody>
</table></div>

Because your app decides, a developer-determined offer cannot be bought outside the app. Google's own example is a win-back offer, 50% off for 3 months, tagged `WINBACK-50-OFF` ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

Play also watches for people who try to get around trial rules. A customer who does not meet the criteria can still buy the base plan, without the trial or intro price.

## How do I buy a specific base plan or offer in code?<a class="h-anchor" href="#how-do-i-buy-a-specific-base-plan-or-offer-in-code" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-buy-a-specific-base-plan-or-offer-in-code}

`queryProductDetailsAsync` returns subscription details with up to 50 offers the user is eligible for. If your app shows an offer that is out of date and the user picks it, Play tells them they are not eligible and lets them buy the base plan ([Android Developers](https://developer.android.com/google/play/billing/integrate)). Do not cache `ProductDetails`, because stale objects can make `launchBillingFlow` fail.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// productDetails comes from queryProductDetails(...), as in Google's integration guide.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> options </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> productDetails.subscriptionOfferDetails.</span><span style="color:var(--code-function)">orEmpty</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// offerId is null for the plain base plan and set for an offer.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> winback </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> options.</span><span style="color:var(--code-function)">firstOrNull</span><span style="color:var(--code-fg)"> { </span><span style="color:var(--code-string)">"WINBACK-50-OFF"</span><span style="color:var(--code-keyword)"> in</span><span style="color:var(--code-fg)"> it.offerTags }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> basePlan </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> options.</span><span style="color:var(--code-function)">firstOrNull</span><span style="color:var(--code-fg)"> { it.offerId </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-fg)"> it.basePlanId </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-string)"> "monthly"</span><span style="color:var(--code-fg)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> chosen </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> winback ?: basePlan ?: </span><span style="color:var(--code-keyword)">return</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> params </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> BillingFlowParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setProductDetailsParamsList</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        listOf</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            BillingFlowParams.ProductDetailsParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">                .</span><span style="color:var(--code-function)">setProductDetails</span><span style="color:var(--code-fg)">(productDetails)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">                .</span><span style="color:var(--code-function)">setOfferToken</span><span style="color:var(--code-fg)">(chosen.offerToken)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">                .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">billingClient.</span><span style="color:var(--code-function)">launchBillingFlow</span><span style="color:var(--code-fg)">(activity, params)</span></span></code></pre></div>

`getOfferTags`, `getOfferId`, `getBasePlanId` and `getOfferToken` are methods of `SubscriptionOfferDetails` ([Android Developers](https://developer.android.com/reference/com/android/billingclient/api/ProductDetails.SubscriptionOfferDetails)). Each pricing phase tells you the price, billing period and cycle count ([reference](https://developer.android.com/reference/com/android/billingclient/api/ProductDetails.PricingPhase)). Use them to show the customer the exact terms before they tap buy.

Google's pages also note that, by August 31, 2026, new apps and updates must use Play Billing Library 8 or later, and that an extension to November 1, 2026 can be requested ([Android Developers](https://developer.android.com/google/play/billing/subscriptions)). Check that your library is current.

## How does the RevenueCat SDK pick an offer?<a class="h-anchor" href="#how-does-the-revenuecat-sdk-pick-an-offer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-the-revenuecat-sdk-pick-an-offer}

If you pass a `Package` or `StoreProduct` to `PurchaseParams.Builder`, RevenueCat's Android SDK picks the offer for you in this order ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers)):

1. The longest free trial the customer is eligible for.
2. If none, the cheapest introductory period they are eligible for.
3. If none, the base plan.

Two cautions from the same page. Developer-determined offers count in that automatic choice, so tag any offer you never want applied automatically with `rc-ignore-offer`. And `subscriptionOptions` holds only the offers this customer is eligible for. To choose by hand:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> basePlan </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> storeProduct.subscriptionOptions?.basePlan</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> freeTrial </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> storeProduct.subscriptionOptions?.freeTrial</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> lapsed </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> storeProduct.subscriptionOptions?.</span><span style="color:var(--code-function)">withTag</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"lapsed-customers"</span><span style="color:var(--code-fg)">)?.</span><span style="color:var(--code-function)">firstOrNull</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)">lapsed?.</span><span style="color:var(--code-function)">let</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    Purchases.sharedInstance.</span><span style="color:var(--code-function)">purchaseWith</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        PurchaseParams.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(activity, it).</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">(),</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        onError </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> { error, userCancelled </span><span style="color:var(--code-keyword)">-></span><span style="color:var(--code-comment);font-style:italic"> /* handle */</span><span style="color:var(--code-fg)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        onSuccess </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> { transaction, customerInfo </span><span style="color:var(--code-keyword)">-></span><span style="color:var(--code-comment);font-style:italic"> /* grant access */</span><span style="color:var(--code-fg)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue works with the same RevenueCat SDK calls, so the code above does not change. The server side adds three things:

- **Products.** Create each Play product with `store_identifier` `subscriptionId:basePlanId`. A bare subscription ID such as `pro` matches every base plan of that subscription ([Android tutorial](/blog/android-google-play-billing-subscriptions)).
- **Offer records.** Each period stores its offer: a free-trial phase gets `offer_type: free_trial`, an introductory phase `introductory`, and a later period of an offer `unspecified`. `offer_code` holds the Google offer ID in webhooks and exports ([offer table](https://up.vocostar.com/docs/guides/win-back-offers)).
- **Notifications.** Real-time developer notifications make FullRevenue read the purchase again from the Play Developer API, so a trial converting or an offer ending shows up as a renewal event ([subscription lifecycle](https://up.vocostar.com/docs/concepts/subscriptions-and-events)).

You create base plans and offers in Play Console. FullRevenue's `create_in_store` call makes only the subscription and one listing, and leaves base plans and prices to the console. Google Play has no separate win-back type, so build one as a developer-determined offer and tag it.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. See also the [Google Play store page](https://up.vocostar.com/stores/google-play), the [Android SDK guide](https://up.vocostar.com/sdks/android) and our [Android billing tutorial](/blog/android-google-play-billing-subscriptions).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can one Google Play subscription have monthly and annual prices?<a class="h-anchor" href="#can-one-google-play-subscription-have-monthly-and-annual-prices" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-one-google-play-subscription-have-monthly-and-annual-prices}

Yes. Make a base plan for each billing period. Google's example subscription has a monthly auto-renewing plan, a monthly prepaid plan and an annual auto-renewing plan ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

### What happens if a user is not eligible for the offer I show?<a class="h-anchor" href="#what-happens-if-a-user-is-not-eligible-for-the-offer-i-show" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-if-a-user-is-not-eligible-for-the-offer-i-show}

Play tells them they are not eligible and lets them buy the base plan instead. Refresh the product details so your paywall shows only offers that user can get ([Android Developers](https://developer.android.com/google/play/billing/integrate)).

### Can I delete an offer or base plan?<a class="h-anchor" href="#can-i-delete-an-offer-or-base-plan" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-delete-an-offer-or-base-plan}

No. You can deactivate it. Existing subscribers keep going until they cancel, and IDs cannot be reused ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

### How do I give a free trial to new subscribers only?<a class="h-anchor" href="#how-do-i-give-a-free-trial-to-new-subscribers-only" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-give-a-free-trial-to-new-subscribers-only}

Create an offer on an auto-renewing base plan with the eligibility "New customer acquisition", one free trial phase and the regions you want. Choose whether "new" means never had this subscription or never had any subscription in the app ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

### Does a free trial on Google Play work like Apple's?<a class="h-anchor" href="#does-a-free-trial-on-google-play-work-like-apples" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-a-free-trial-on-google-play-work-like-apples}

The idea is the same, but Play models it as an offer phase of 3 days to 3 years, and eligibility is part of the offer. On Apple, the introductory offer is a separate object and each customer gets one per subscription group ([Apple](https://developer.apple.com/app-store/subscriptions/)).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
