+++
title = "How to sell a lifetime purchase next to a subscription | FullRevenue"
description = "A lifetime plan is a non-consumable on iOS and a one-time product on Google Play, never part of a subscription group."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "lifetime-purchase-and-subscriptions"
path = "/blog/lifetime-purchase-and-subscriptions"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How to sell a lifetime purchase next to a subscription {#how-to-sell-a-lifetime-purchase-next-to-a-subscription}

To sell a lifetime plan next to a subscription, create the lifetime plan as a non-consumable in App Store Connect and as a one-time product in Google Play Console, then attach it and every subscription to one entitlement such as `pro`. Your app checks that entitlement, not the product. A lifetime product cannot join a subscription group, so the store will not end an active subscription when someone buys lifetime. Your app must tell that customer to cancel the subscription.

This post covers product setup, the entitlement check in code, subscribers who buy lifetime, refunds, Family Sharing and restore. Every Apple, Google and RevenueCat fact links its source and was checked in October 2026.

![A lifetime non-consumable and monthly and annual subscriptions all point to one pro entitlement, with notes on refunds, Family Sharing and subscribers who buy lifetime](/blog/assets/lifetime-purchase-and-subscriptions/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Product type.** On iOS, lifetime is a [non-consumable](https://up.vocostar.com/glossary/consumable-and-non-consumable-in-app-purchase): Apple says it "is purchased once and does not expire" ([Apple](https://developer.apple.com/help/app-store-connect/reference/in-app-purchase-types)). On Google Play it is a non-consumable one-time product, which "cannot be purchased again" ([Google](https://developer.android.com/google/play/billing/one-time-products)).
- **No subscription group.** Apple's [subscription groups](https://up.vocostar.com/glossary/subscription-group) hold auto-renewable subscriptions only ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/offer-auto-renewable-subscriptions)). Lifetime sits outside the group.
- **One entitlement.** Attach the monthly, annual and lifetime products to the same [entitlement](https://up.vocostar.com/glossary/entitlement). Your app asks one question: is `pro` active?
- **Subscribers who buy lifetime** keep paying until they cancel. Show them Apple's manage sheet or Google's subscription page right after the purchase.
- **Refunds and Family Sharing** can take lifetime access away. Your server must hear about both.

## Why can't lifetime go in a subscription group?<a class="h-anchor" href="#why-cant-lifetime-go-in-a-subscription-group" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-cant-lifetime-go-in-a-subscription-group}

A subscription group is a set of auto-renewable subscriptions, and "users can subscribe to one subscription product per group at a time" ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/offer-auto-renewable-subscriptions)). That rule is what makes an upgrade from monthly to annual replace the old plan. A non-consumable is a different product type, so it never enters a group.

Google Play works the same way. Subscriptions have base plans and offers. A lifetime plan is a one-time product, "a single transaction that grants access to the purchased content permanently" ([Google](https://developer.android.com/google/play/billing/one-time-products)). It is not a base plan.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>App Store</th>
<th>Google Play</th>
</tr>
</thead>
<tbody>
<tr>
<td>Lifetime product type</td>
<td>Non-consumable</td>
<td>One-time product, non-consumable</td>
</tr>
<tr>
<td>Can join a subscription group or base plan</td>
<td>No</td>
<td>No</td>
</tr>
<tr>
<td>Found again on a new device</td>
<td>Yes, in <code>Transaction.currentEntitlements</code></td>
<td>Yes, from <code>queryPurchasesAsync</code></td>
</tr>
</tbody>
</table></div>

The Google row matters most. Google says your app or server must acknowledge a purchase "within three days so that the purchase isn't automatically refunded and entitlement revoked". For a non-consumable, you acknowledge it and never consume it ([Google](https://developer.android.com/google/play/billing/integrate)). If you consume it by mistake, the customer can buy lifetime again and loses what they paid for.

## How do I check one entitlement for both?<a class="h-anchor" href="#how-do-i-check-one-entitlement-for-both" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-check-one-entitlement-for-both}

Write one check that passes for an active subscription or an owned lifetime product, and use it on every screen.

### With StoreKit 2 alone<a class="h-anchor" href="#with-storekit-2-alone" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#with-storekit-2-alone}

`Transaction.currentEntitlements` returns each non-consumable and the latest transaction of each auto-renewable subscription that is subscribed or in its grace period. Refunded and revoked products do not appear ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)). That makes the check short:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> StoreKit</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Every product that gives Pro access, lifetime included.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> proProducts: </span><span style="color:var(--code-type)">Set</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">></span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro_annual</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro_lifetime</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">]</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> hasPro</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> -></span><span style="color:var(--code-type)"> Bool</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Transaction.currentEntitlements </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Skip anything StoreKit could not verify.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        guard</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> transaction</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">else</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> continue</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-fg)"> proProducts.</span><span style="color:var(--code-function)">contains</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transaction.productID</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            return</span><span style="color:var(--code-constant)"> true</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-constant)"> false</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

This covers one Apple account on one platform. It does not know about a Google Play or web purchase. Our post on [sharing one subscription across iOS, Android and the web](/blog/share-subscription-across-ios-android-web) explains why that needs a server and one account ID.

### With the RevenueCat SDK<a class="h-anchor" href="#with-the-revenuecat-sdk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#with-the-revenuecat-sdk}

With the RevenueCat SDK, you attach all three products to the `pro` entitlement on the server. RevenueCat's docs say that several products may grant the same entitlement, and that a non-consumable grants it forever ([RevenueCat](https://www.revenuecat.com/docs/getting-started/entitlements)). The app then reads `entitlements.active` ([RevenueCat](https://www.revenuecat.com/docs/customers/customer-info)):

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> RevenueCat</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> proStatus</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> throws</span><span style="color:var(--code-punct)"> -></span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">isPro: </span><span style="color:var(--code-type)">Bool</span><span style="color:var(--code-fg)">, ownsLifetime: </span><span style="color:var(--code-type)">Bool</span><span style="color:var(--code-fg)">, hasSubscription: </span><span style="color:var(--code-type)">Bool</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> info </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">customerInfo</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> info.entitlements.active</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> !=</span><span style="color:var(--code-constant)"> nil</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> ownsLifetime </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> info.nonSubscriptionTransactions.</span><span style="color:var(--code-function)">contains</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> $0</span><span style="color:var(--code-fg)">.productIdentifier </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_lifetime</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> hasSubscription </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> !</span><span style="color:var(--code-fg)">info.activeSubscriptions.isEmpty</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">isPro, ownsLifetime, hasSubscription</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-fg)">Purchases.sharedInstance.</span><span style="color:var(--code-function)">getCustomerInfoWith</span><span style="color:var(--code-fg)"> { info </span><span style="color:var(--code-keyword)">-></span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    val</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> info.entitlements.active.</span><span style="color:var(--code-function)">containsKey</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"pro"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    showPro</span><span style="color:var(--code-fg)">(isPro)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

The same code runs against RevenueCat or FullRevenue. Only the SDK's proxy URL changes.

## What if a subscriber buys lifetime?<a class="h-anchor" href="#what-if-a-subscriber-buys-lifetime" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-if-a-subscriber-buys-lifetime}

The subscription keeps renewing. The stores treat the two purchases as separate products, and neither store ends one when the other is bought. Your app should catch this case and ask the customer to cancel.

1. **Detect it.** After a lifetime purchase, check whether the customer still has an active subscription. The `ownsLifetime && hasSubscription` result above does this.
2. **Tell them in plain words.** For example: "You now own Pro for life. Your monthly plan will still renew until you cancel it. Cancel it now so you are not charged again."
3. **Open the store's own screen.** On iOS, call `AppStore.showManageSubscriptions(in:)`, or `manageSubscriptionsSheet(isPresented:)` in SwiftUI. It shows the same sheet as the Settings app, with the option to cancel ([Apple](https://developer.apple.com/documentation/storekit/appstore/showmanagesubscriptions(in:))). Apple asks you to "always make it easy" to reach that screen ([Apple](https://developer.apple.com/app-store/subscriptions/)).
4. **On Android, open the subscription's own page** in Google Play with a deep link ([Google](https://developer.android.com/google/play/billing/subscriptions)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Opens Google Play on this subscription, where the customer can cancel.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> uri </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Uri.</span><span style="color:var(--code-function)">parse</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-string)">    "https://play.google.com/store/account/subscriptions?sku=pro&#x26;package=com.example.app"</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-function)">startActivity</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-function)">Intent</span><span style="color:var(--code-fg)">(Intent.ACTION_VIEW, uri))</span></span></code></pre></div>

On Google Play you can also stop the renewal from your server. Google's cancel method turns renewal off, and "the subscription remains valid until its expiration time" ([Google](https://developers.google.com/android-publisher/api-ref/rest/v3/purchases.subscriptions/cancel)). Ask the customer first.

The best fix is to avoid the case. You can hide the lifetime option from paying subscribers, or show it with a note that they must cancel their plan. A [manage button](/blog/share-subscription-across-ios-android-web) on your settings screen also helps.

## What happens when a lifetime purchase is refunded?<a class="h-anchor" href="#what-happens-when-a-lifetime-purchase-is-refunded" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-when-a-lifetime-purchase-is-refunded}

Access should end. On the App Store, Apple sends a `REFUND` notification for non-consumables as well as subscriptions, and a refunded product leaves `Transaction.currentEntitlements` ([Apple](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype), [Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)). If Apple later sends `REFUND_REVERSED`, Apple says your app "needs to reinstate" the content.

On Google Play, the Voided Purchases API lists refunds, chargebacks and cancellations for one-time orders and subscriptions. It only reaches back 30 days ([Google](https://developers.google.com/android-publisher/voided-purchases)), so check it at least that often.

Apple may also ask you for consumption information before it decides on a refund. Our post on [Apple refund requests](/blog/apple-refund-requests-consumption-info) covers that flow.

## Does Family Sharing apply to lifetime purchases?<a class="h-anchor" href="#does-family-sharing-apply-to-lifetime-purchases" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-family-sharing-apply-to-lifetime-purchases}

On the App Store, yes, if you turn it on. Family Sharing works for auto-renewable subscriptions and non-consumables, and "once you turn on Family Sharing for an In-App Purchases in App Store Connect, you can't turn it off" ([Apple](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/turn-on-family-sharing-for-in-app-purchases)). Decide before launch.

Shared access can end. Apple sends `REVOKE` when the buyer turns off sharing, leaves the family, or gets a refund ([Apple](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype)). Each transaction also carries an ownership type, so you can tell the buyer from a family member ([Apple](https://developer.apple.com/app-store/subscriptions/)). See the [Family Sharing](https://up.vocostar.com/glossary/family-sharing) glossary entry for the subscription side.

## How does restore work for lifetime?<a class="h-anchor" href="#how-does-restore-work-for-lifetime" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-restore-work-for-lifetime}

A lifetime purchase must come back on a new phone. On iOS, StoreKit 2 has the transactions on first launch, and `Transaction.currentEntitlements` already lists the non-consumable. Apple says to call `AppStore.sync()` only from a button, such as Restore purchases ([Apple](https://developer.apple.com/documentation/storekit/appstore/sync())). On Android, call `queryPurchasesAsync` when the app connects to Google Play, which covers purchases made on another device ([Google](https://developer.android.com/google/play/billing/integrate)).

Our [restore purchases guide](/blog/restore-purchases-ios-android) covers App Review's rules and who owns a restored purchase. The FullRevenue help page on [restore](/docs/help/restore-purchases) covers the server side.

## How should I price lifetime?<a class="h-anchor" href="#how-should-i-price-lifetime" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-should-i-price-lifetime}

We found no lifetime price data published this month that we could check, so this section has no benchmark numbers. Start from your annual price. A lifetime plan is paid once, so it must earn what several years of a subscription would earn from the same customer. Then test it: put lifetime in one paywall variant and keep it out of another, and compare revenue per visitor.

For subscription prices, trials and regional pricing, read our [pricing guide](/blog/subscription-app-pricing-guide) and [weekly vs annual](/blog/weekly-vs-annual-subscriptions). The [subscription revenue calculator](https://up.vocostar.com/tools/subscription-revenue-calculator) helps you model plans side by side.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue's entitlement engine handles lifetime purchases, and its tests cover lifetime, refunds, grace periods, promotional grants and transfers. Here is what the docs describe:

- **A product type for lifetime.** Create the product with `type: non_consumable` and attach it to `pro` next to your subscriptions ([Products and entitlements](/docs/concepts/products-and-entitlements)).
- **Clear rules.** A lifetime purchase never ends unless it is refunded, and when a customer owns both, the lifetime purchase wins. Consumables never grant an entitlement.
- **A lifetime package.** Put the product in the `$rc_lifetime` package, so `offering.lifetime` works in the SDK ([Offerings and packages](/docs/concepts/offerings-and-packages)).
- **Google acknowledgement and refunds.** FullRevenue acknowledges Google Play purchases within the 3-day limit, and checks Google's voided purchases once a day ([Google Play setup](/docs/guides/google-play)). Apple's `REFUND` notification ends access ([App Store setup](/docs/guides/app-store)).
- **An event for each lifetime sale.** A one-time purchase sends `NON_RENEWING_PURCHASE` to your [webhooks](https://up.vocostar.com/features/webhooks), so you can email a buyer who still has a subscription ([Subscriptions and events](/docs/concepts/subscriptions-and-events)).
- **A Manage button in the app.** The [Customer Center](https://up.vocostar.com/features/customer-center) has a Manage path that opens the store's subscription screen ([Customer Center guide](/docs/guides/customer-center)). [Refund Control](https://up.vocostar.com/features/refund-control) answers Apple's refund requests for lifetime purchases too ([Refund Control guide](/docs/guides/refund-control)).

New apps install the FullRevenue SDK, and apps on the RevenueCat SDK switch by changing one line, the proxy URL. The server is open source (AGPL-3.0), the FullRevenue SDKs are MIT, and you can export all your data at any time. RevenueCat is free up to $2,500 in monthly tracked revenue, then 1% of all of it ([RevenueCat](https://www.revenuecat.com/pricing)). FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month ([pricing](https://up.vocostar.com/pricing)). RevenueCat has more years in production. A real App Store sandbox purchase has run end to end against FullRevenue (2026-10-02), but Google Play has not yet, so test each store in its sandbox before launch. The [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) lists the other differences.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can I put a lifetime purchase in a subscription group?<a class="h-anchor" href="#can-i-put-a-lifetime-purchase-in-a-subscription-group" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-put-a-lifetime-purchase-in-a-subscription-group}

No. Apple's subscription groups hold auto-renewable subscriptions ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/offer-auto-renewable-subscriptions)). Create lifetime as a non-consumable and link it to the subscriptions through one entitlement.

### Does buying lifetime cancel my customer's subscription?<a class="h-anchor" href="#does-buying-lifetime-cancel-my-customers-subscription" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-buying-lifetime-cancel-my-customers-subscription}

No. The subscription renews until the customer cancels it. Show Apple's manage sheet ([Apple](https://developer.apple.com/documentation/storekit/appstore/showmanagesubscriptions(in:))) or Google's subscription page ([Google](https://developer.android.com/google/play/billing/subscriptions)) right after the purchase.

### Should a Google Play lifetime product be consumed?<a class="h-anchor" href="#should-a-google-play-lifetime-product-be-consumed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-a-google-play-lifetime-product-be-consumed}

No. Acknowledge it within three days and never consume it ([Google](https://developer.android.com/google/play/billing/integrate)). A consumed product can be bought again and no longer shows as owned.

### Can family members use a lifetime purchase?<a class="h-anchor" href="#can-family-members-use-a-lifetime-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-family-members-use-a-lifetime-purchase}

On the App Store, yes, when you turn on Family Sharing for the product. You cannot turn it off later ([Apple](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/turn-on-family-sharing-for-in-app-purchases)).

### Does a refund remove lifetime access?<a class="h-anchor" href="#does-a-refund-remove-lifetime-access" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-a-refund-remove-lifetime-access}

It should. Apple sends `REFUND` for non-consumables ([Apple](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype)), and Google lists refunded one-time orders in the Voided Purchases API for 30 days ([Google](https://developers.google.com/android-publisher/voided-purchases)).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
