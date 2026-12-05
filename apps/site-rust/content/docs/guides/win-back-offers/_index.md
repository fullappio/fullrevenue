+++
title = "How do win-back offers work with FullRevenue? | FullRevenue Docs"
description = "Apple's iOS 18 win-back offers work with the RevenueCat SDK and FullRevenue unchanged."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "win-back-offers"
path = "/docs/guides/win-back-offers"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do win-back offers work with FullRevenue? {#how-do-win-back-offers-work-with-fullrevenue}

Win-back offers are discounted or free periods Apple shows to customers whose subscription lapsed (iOS 18 and later). **The RevenueCat SDK does all win-back work on the device**, so your app code stays the same: `eligibleWinBackOffers(forProduct:)` asks StoreKit which offers the customer can redeem, and `purchase(product:winBackOffer:)` adds StoreKit's win-back purchase option. Unlike promotional offers, win-back offers need no signature from the server. RevenueCat describes the app side in its [iOS subscription offers guide](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/ios-subscription-offers).

What the server does:
- **Grants access.** A win-back purchase is a resubscription in the same subscription group, so it arrives as a `RENEWAL` event with the same `original_transaction_id`, and the customer's entitlement is active again.
- **Records the offer.** Each subscription period and each transaction stores its offer type and the store's offer id.
- **Keeps Apple's eligibility list.** Apple's renewal info names the win-back offers the customer may redeem now; FullRevenue stores that list each time it reads the renewal info.

## Before you start<a class="h-anchor" href="#before-you-start" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#before-you-start}
1. Create the win-back offer in App Store Connect on a subscription that App Review has approved. RevenueCat's [iOS subscription offers guide](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/ios-subscription-offers) walks through the fields: offer identifier, publish dates, priority and the eligibility rules.
2. Add the app's **In-App Purchase key** in FullRevenue. FullRevenue needs it to read the renewal info and the full purchase history. See [Connect the App Store](/docs/guides/app-store).
3. Turn on **App Store Server Notifications**. Customers can redeem a win-back offer in the App Store without opening your app (streamlined purchasing); the notification is how FullRevenue hears about it.

## What you see after a win-back purchase<a class="h-anchor" href="#what-you-see-after-a-win-back-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-you-see-after-a-win-back-purchase}
The webhook is a `RENEWAL` with the offer id in `offer_code`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">api_version</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">1.0</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">event</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">RENEWAL</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">app_user_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">user_1</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">product_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">period_type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">NORMAL</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">transaction_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2000000007</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">original_transaction_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2000000001</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">price_in_purchased_currency</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 4.99</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">offer_code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">comeback_50</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">APP_STORE</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

(Shortened; the full payload is on [Webhook events](/docs/api/webhook-events#renewal).)

- A **paid** win-back period has `period_type: NORMAL`; a **free** one is `TRIAL`. RevenueCat reports Apple's paid promotional and win-back offers as normal periods too.
- The transaction export's `offer` and `offer_type` columns say `comeback_50` and `win_back`. See [Integrations and data exports](/docs/guides/integrations).

`offer_code` and `offer_type` cover every store offer, not only win-back:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store offer</th>
<th><code>offer_type</code></th>
<th><code>offer_code</code></th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store free introductory offer</td>
<td><code>free_trial</code></td>
<td>null</td>
</tr>
<tr>
<td>App Store paid introductory offer</td>
<td><code>introductory</code></td>
<td>null</td>
</tr>
<tr>
<td>App Store promotional offer</td>
<td><code>promotional</code></td>
<td>the offer identifier</td>
</tr>
<tr>
<td>App Store offer code</td>
<td><code>offer_code</code></td>
<td>the offer identifier</td>
</tr>
<tr>
<td>App Store win-back offer</td>
<td><code>win_back</code></td>
<td>the offer identifier</td>
</tr>
<tr>
<td>Google Play offer, free-trial phase</td>
<td><code>free_trial</code></td>
<td>the offer id</td>
</tr>
<tr>
<td>Google Play offer, introductory-price phase</td>
<td><code>introductory</code></td>
<td>the offer id</td>
</tr>
<tr>
<td>Google Play offer on a later period</td>
<td><code>unspecified</code></td>
<td>the offer id</td>
</tr>
</tbody>
</table></div>

Google Play has no separate win-back offer type. An offer you build for lapsed subscribers in Play Console (a "developer determined" offer) arrives with its offer id like any other offer.

## Find customers who can be won back<a class="h-anchor" href="#find-customers-who-can-be-won-back" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#find-customers-who-can-be-won-back}
Apple's eligibility list is readable per customer:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/customers/user_1/win_back_offers</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">list</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">items</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">win_back_offer_eligibility</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">subscription_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">sub_4kq0x2m9a7c1d8e3</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">product_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">app_store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">offer_ids</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">comeback_50</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">updated_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1790800914034</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  ],</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">next_page</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">/v2/projects/proj18pzzkao/customers/user_1/win_back_offers</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

`offer_ids` is Apple's list, best offer first, and is empty when Apple offers the customer nothing. `updated_at` says when FullRevenue last read it. Use it to send a lapsed customer the offer's link from your own email tool. This endpoint is a FullRevenue extension; RevenueCat's API has no equivalent. Reference: [REST API v2](/docs/api/rest-v2#list-the-win-back-offers-apple-lets-a-customer-redeem).

## Known limits<a class="h-anchor" href="#known-limits" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#known-limits}
- No real win-back offer has been redeemed against FullRevenue yet; the flow is tested with signed test transactions and a mocked App Store.
- The charts have no "offer type" dimension yet.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Connect the App Store](/docs/guides/app-store)
- [Webhooks](/docs/guides/webhooks)
- [Offline entitlements](/docs/guides/offline-entitlements)
