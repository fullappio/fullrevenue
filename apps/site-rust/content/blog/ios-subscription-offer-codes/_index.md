+++
title = "iOS subscription offer codes: create, redeem and track | FullRevenue"
description = "How App Store offer codes work for subscriptions: create one-time-use or custom codes, share them, redeem them in your app, and track every redemption."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "ios-subscription-offer-codes"
path = "/blog/ios-subscription-offer-codes"
active_nav = "/blog"
og_type = "article"
image = "og/blog/ios-subscription-offer-codes.png"
image_width = 1200
image_height = 630
image_alt = "iOS subscription offer codes: create, redeem and track | FullRevenue"
modified = "2026-11-23"
+++


# iOS subscription offer codes: create, redeem and track {#ios-subscription-offer-codes-create-redeem-and-track}

An offer code is a code you create in App Store Connect that gives a customer a free or discounted subscription for a set time. You create it, send it by email, link or print, and the customer redeems it in the App Store or in a sheet inside your app. Apple sends your server a notification, and the transaction carries the offer type "code" so you can count it.

This post walks through all four steps with the Swift code, the limits Apple sets, and how a backend such as FullRevenue records each redemption. Every Apple and RevenueCat fact links its source and was checked in October 2026.

![Four boxes in a row: create the offer in App Store Connect, distribute the codes, the customer redeems them, you track the redemption](/blog/assets/ios-subscription-offer-codes/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Two production code types.** One-time-use codes are unique and each works once. Custom codes are a word you choose, such as `SPRINGPROMO`, with a redemption limit you set ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-offer-codes)).
- **Limits.** Each app can have up to 1,000,000 codes per quarter, shared across all its subscriptions. Codes expire after six months at most ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-offer-codes)).
- **Offer types.** Free, pay as you go or pay up front, for new, existing or expired subscribers, as you choose (same source).
- **Redeem.** Customers use a redemption link, the App Store's code entry, or your in-app sheet. In SwiftUI that is `offerCodeRedemption`, in UIKit `presentOfferCodeRedeemSheet` ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).
- **Track.** In the app, `transaction.offer?.type == .code`. On your server, `offerType` is `3` and the notification type is `OFFER_REDEEMED`, `SUBSCRIBED` or `ONE_TIME_CHARGE` (same Apple page).

## Which type of offer code should I use?<a class="h-anchor" href="#which-type-of-offer-code-should-i-use" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-type-of-offer-code-should-i-use}

Apple lets you pick per offer. The choice depends on how many people you will reach and how tightly you want to control access.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>One-time-use codes</th>
<th>Custom codes</th>
</tr>
</thead>
<tbody>
<tr>
<td>What it looks like</td>
<td>Unique codes, one per person</td>
<td>One word you choose, up to 64 characters</td>
</tr>
<tr>
<td>Batch size</td>
<td>500 to 25,000 per batch</td>
<td>Redemption limit up to 25,000 per batch</td>
</tr>
<tr>
<td>Expiry</td>
<td>Six months at most</td>
<td>Optional, six months at most when set</td>
</tr>
<tr>
<td>Each customer can redeem</td>
<td>One code per offer</td>
<td>One code per offer</td>
</tr>
<tr>
<td>Best for</td>
<td>Small campaigns, restricted access</td>
<td>Large campaigns, mass distribution</td>
</tr>
</tbody>
</table></div>

Source for the table: [Apple, Set up offer codes](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-offer-codes). You can make more than one batch for the same offer. Custom codes cannot be edited after you create them, and a custom code cannot be shared between two offers for the same app unless you deactivate it first.

## How do I create an offer code in App Store Connect?<a class="h-anchor" href="#how-do-i-create-an-offer-code-in-app-store-connect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-create-an-offer-code-in-app-store-connect}

Use an account with the Account Holder, Admin, App Manager or Marketing role. Apple's [offer code guide](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-offer-codes) gives the full steps. The short version:

1. Open your app, then **Subscriptions**, choose the group and the subscription.
2. In **Subscription Prices**, click **+** and choose **Create Offer Codes**.
3. Enter a reference name. You will see it again in Sales and Trends reports and in StoreKit transactions.
4. Pick who is eligible: **new subscribers** (never subscribed in the group), **existing subscribers** (including those in billing retry or a grace period while auto-renew is on) and **expired subscribers**. You can tick more than one.
5. If the subscription has an introductory offer, choose whether code redeemers also get it first.
6. Choose countries, then **Pay as you go**, **Pay up front** or **Free**, the duration and the price.
7. Click **Confirm**. You cannot edit an offer afterward. Create a new one to change eligibility.
8. Open **View all Subscription Pricing**, then **Offer Codes**, select the offer, and click **Create One-Time Use Codes** or **Create Custom Codes**. Codes can take up to an hour before customers can redeem them, and your app must be in the Ready for Sale state.

A "Free" offer has one extra choice. If you tick the box that stops the subscription from renewing at the end of the offer, the customer gets a commitment-free trial.

Apple also warns that existing subscribers can only redeem codes that upgrade them or keep them at the same level of their subscription group ([Apple, subscriptions](https://developer.apple.com/app-store/subscriptions/)). The redemption sheet rejects codes that would cause a downgrade ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).

## How do I distribute offer codes?<a class="h-anchor" href="#how-do-i-distribute-offer-codes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-distribute-offer-codes}

Apple does not send the codes for you. You download the one-time-use codes as a CSV file from App Store Connect and send them through your own channels: email, a printed card, a partner, or a support reply. Apple lists ideas such as a win-back email, event flyers, a referral program, and a code for a customer with a support problem ([Apple](https://developer.apple.com/app-store/subscriptions/)).

You can also build a redemption link. For one-time-use codes, copy the example link from the offer's detail page and add the code to the end. The downloaded file already includes these links. RevenueCat documents the format as `https://apps.apple.com/redeem?ctx=offercodes&id={apple_app_id}&code={code}`, where the ID is your Apple app ID from App Information ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/ios-subscription-offers)). Someone who has not installed your app is asked to download it first.

## How do I let customers redeem a code inside my app?<a class="h-anchor" href="#how-do-i-let-customers-redeem-a-code-inside-my-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-let-customers-redeem-a-code-inside-my-app}

Show Apple's redemption sheet from a button. Apple says customers can redeem only through this sheet, so do not build your own code field ([Apple](https://developer.apple.com/documentation/swiftui/view/offercoderedemption%28options:ispresented:oncompletion:%29)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> SwiftUI</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> StoreKit</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">struct</span><span style="color:var(--code-type)"> RedeemButton</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-type)"> View </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    @</span><span style="color:var(--code-keyword)">State</span><span style="color:var(--code-keyword)"> private</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> showSheet </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-constant)"> false</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    var</span><span style="color:var(--code-fg)"> body: </span><span style="color:var(--code-keyword)">some</span><span style="color:var(--code-fg)"> View </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        Button</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Redeem a code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> showSheet </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            .</span><span style="color:var(--code-function)">offerCodeRedemption</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">options</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> [], </span><span style="color:var(--code-function)">isPresented</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> $showSheet</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">                // On success the result holds the verified transaction.</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">                // Grant access, then call finish() on the transaction.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

With RevenueCat's SDK, one call shows the same sheet:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-fg)">Purchases.shared.</span><span style="color:var(--code-function)">presentCodeRedemptionSheet</span><span style="color:var(--code-punct)">()</span></span></code></pre></div>

RevenueCat says Apple's sheet gives no callback and that the SDK picks up the new transaction and refreshes `CustomerInfo`, so listen for customer info updates. It also reports that the sheet has been unstable, for example not dismissing after a redemption, and suggests redirecting to the redemption URL as a fallback. If you redirect, call `syncPurchases` when the customer returns ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/ios-subscription-offers)).

## What about codes redeemed outside my app?<a class="h-anchor" href="#what-about-codes-redeemed-outside-my-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-about-codes-redeemed-outside-my-app}

Many customers will redeem in the App Store or from a link. Your app must listen for transactions from the moment it launches, or it will miss them. Apple's `Transaction.updates` sequence delivers offer code redemptions, Ask to Buy approvals and purchases made on other devices ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-function)">Task</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">priority</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .background</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Transaction.updates </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        guard</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> transaction</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">else</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> continue</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-fg)"> transaction.offer</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.type </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-fg)"> .code </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">            // A redeemed offer code. transaction.offer?.id is the offer identifier.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        await</span><span style="color:var(--code-fg)"> transaction.</span><span style="color:var(--code-function)">finish</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

At launch, also read `Transaction.currentEntitlements` and `Transaction.unfinished` to catch anything that happened while the app was closed ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).

## How do I track offer code redemptions?<a class="h-anchor" href="#how-do-i-track-offer-code-redemptions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-track-offer-code-redemptions}

There are three places to look. The diagram shows the path a redemption takes.

![Four boxes: the customer redeems a code, Apple creates a transaction and a notification, FullRevenue grants the entitlement and records the offer, and the app and webhooks update](/blog/assets/ios-subscription-offer-codes/redemption-flow.svg)

**On the device.** The code above reads `transaction.offer?.type`. For a redemption that applies to the next renewal, check `offerType` on the subscription's `RenewalInfo`.

**On your server.** Apple's App Store Server API returns `offerIdentifier` and `offerType` in the signed transaction, and an `offerType` of `3` means an offer code. App Store Server Notifications V2 tell you when it happens ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Customer action</th>
<th>Notification type</th>
</tr>
</thead>
<tbody>
<tr>
<td>Redeems a code for a subscription they already have</td>
<td><code>OFFER_REDEEMED</code></td>
</tr>
<tr>
<td>Redeems a code to subscribe for the first time, or to resubscribe</td>
<td><code>SUBSCRIBED</code></td>
</tr>
<tr>
<td>Redeems a code for a consumable, non-consumable or non-renewing product</td>
<td><code>ONE_TIME_CHARGE</code></td>
</tr>
</tbody>
</table></div>

**In App Store Connect.** The offers dashboard analyzes introductory offers, promotional offers, win-back offers and offer codes, and the reference name you chose shows up in Sales and Trends ([Apple](https://developer.apple.com/app-store/subscriptions/)).

## How do I test offer codes?<a class="h-anchor" href="#how-do-i-test-offer-codes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-test-offer-codes}

Apple provides sandbox codes. Open the offer in App Store Connect, find **Sandbox Codes**, and create between 10 and 10,000 codes with an expiry of up to six months. On a device signed in to a Sandbox Apple Account, open the sandbox account settings, tap **Initiate Transaction**, choose **Offer Codes** and redeem one. If your app has the sheet, test it there too. The sandbox has no redemption limit per account but does apply eligibility rules to subscription codes, so clear the sandbox purchase history to test again ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).

For a local test with no Apple servers, add an offer code to the product in an Xcode StoreKit configuration file and use **Debug, StoreKit, Manage Transactions** to simulate a redemption from outside the app (same source). Our guide to [testing in-app purchases](/blog/sandbox-testing-in-app-purchases) covers every test environment.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue works with the RevenueCat SDK, so `presentCodeRedemptionSheet()` and the redemption link work the same way. The server side needs two things from [the App Store setup guide](https://up.vocostar.com/docs/guides/app-store): your In-App Purchase key, which lets FullRevenue read the full history, and your App Store Server Notifications URL, which is how it hears about a redemption made in the App Store with your app closed.

What FullRevenue records for each redemption:

- The period gets `offer_type: offer_code`, and `offer_code` holds the offer identifier.
- Webhooks send `INITIAL_PURCHASE` or `RENEWAL` events with `offer_code` filled in, and the transaction export has `offer` and `offer_type` columns ([offer fields](https://up.vocostar.com/docs/guides/win-back-offers)).
- The customer gets the entitlement as with any purchase.

Today the revenue charts have no offer-type breakdown. Count redemptions from the webhook or the export, or from Apple's offers dashboard. Redeem one sandbox code before launch and check it on the customer page.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. See also [win-back offers](https://up.vocostar.com/docs/guides/win-back-offers), the [App Store store page](https://up.vocostar.com/stores/app-store), [webhooks](https://up.vocostar.com/features/webhooks) and the [iOS SDK guide](https://up.vocostar.com/sdks/ios).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### How many offer codes can I create?<a class="h-anchor" href="#how-many-offer-codes-can-i-create" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-many-offer-codes-can-i-create}

Each app can have up to 1,000,000 codes per quarter, shared across its subscriptions. One-time-use batches hold 500 to 25,000 codes, and custom codes take a redemption limit of up to 25,000 per batch. You can create more batches for the same offer ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-offer-codes)).

### Can an existing subscriber redeem an offer code?<a class="h-anchor" href="#can-an-existing-subscriber-redeem-an-offer-code" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-an-existing-subscriber-redeem-an-offer-code}

Yes, if you set the offer's eligibility to include existing subscribers, and only when the code upgrades them or keeps them at the same level of the subscription group. A code that would downgrade them is rejected ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).

### Do offer codes work in the App Store without my app installed?<a class="h-anchor" href="#do-offer-codes-work-in-the-app-store-without-my-app-installed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-offer-codes-work-in-the-app-store-without-my-app-installed}

Yes. A customer can enter the code in the App Store or open a redemption link. If your app is missing, the redemption flow asks them to download it ([Apple](https://developer.apple.com/documentation/storekit/supporting-offer-codes-in-your-app)).

### Do offer codes renew at the full price afterward?<a class="h-anchor" href="#do-offer-codes-renew-at-the-full-price-afterward" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-offer-codes-renew-at-the-full-price-afterward}

Yes by default. At the end of the offer the subscription renews at the standard price. For free offers you can tick a box that stops auto-renewal, which gives a trial with no commitment ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-offer-codes)).

### How is an offer code different from a promotional offer?<a class="h-anchor" href="#how-is-an-offer-code-different-from-a-promotional-offer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-is-an-offer-code-different-from-a-promotional-offer}

An offer code is redeemed by a code the customer holds, and Apple handles the redemption screen. A promotional offer is chosen by your app and needs a signature from your server. See [iOS promotional offers and the signature](/blog/ios-promotional-offers-signature).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
