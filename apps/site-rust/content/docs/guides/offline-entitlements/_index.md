+++
title = "What happens to my customers&#39; access when FullRevenue is down?"
description = "The RevenueCat SDKs keep paying customers' access while the server answers 5xx, using a product-to-entitlement mapping FullRevenue serves for each app."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "offline-entitlements"
path = "/docs/guides/offline-entitlements"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What happens to my customers' access when FullRevenue is down? {#what-happens-to-my-customers-access-when-fullrevenue-is-down}

**Paying customers keep their access.** The RevenueCat SDKs cache a product-to-entitlement mapping from your server and, when the server answers with a 5xx, compute the customer's entitlements on the device from the store's own record of their purchases. This is the SDKs' "offline entitlements" feature, described in RevenueCat's [customer info docs](https://www.revenuecat.com/docs/customers/customer-info#offline-entitlements). It needs nothing from you beyond the normal setup.

## How it works<a class="h-anchor" href="#how-it-works" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-it-works}
1. The SDK fetches `GET /v1/product_entitlement_mapping` and caches it. It refreshes it when the copy is 25 hours old.
2. When `GET /v1/subscribers/{app_user_id}` or `POST /v1/receipts` answers 5xx and no customer info is cached, the SDK reads the active purchases from StoreKit or Google Play and looks each product up in the mapping.
3. The result is marked as verified on the device and is not cached. The purchase stays unfinished, so the SDK posts it again once the server is back.

FullRevenue answers 5xx for its own failures and for store outages, never 4xx, so this path is always taken when it should be. See [4xx vs 5xx on receipts](/docs/help/receipt-errors-4xx-vs-5xx).

## What the mapping contains<a class="h-anchor" href="#what-the-mapping-contains" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-mapping-contains}
Each app key gets its own app's products, keyed the way that app's SDK looks them up:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store</th>
<th>Product in FullRevenue</th>
<th>Keys in the mapping</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td><code>pro_monthly</code></td>
<td><code>pro_monthly</code></td>
</tr>
<tr>
<td>App Store, iOS 26.4 billing plan</td>
<td><code>pro_annual:monthly</code></td>
<td><code>pro_annual:monthly</code> (base plan <code>monthly</code>)</td>
</tr>
<tr>
<td>App Store, up-front billing plan</td>
<td><code>pro_annual:upFront</code></td>
<td><code>pro_annual</code></td>
</tr>
<tr>
<td>Google Play</td>
<td><code>pro:monthly</code> and <code>pro:annual</code></td>
<td><code>pro:monthly</code>, <code>pro:annual</code>, and <code>pro</code></td>
</tr>
<tr>
<td>Google Play, product without a base plan</td>
<td><code>legacy_pro</code></td>
<td><code>legacy_pro</code></td>
</tr>
</tbody>
</table></div>

- **Google Play's bare key** (`pro` above) carries the entitlements of **every** base plan of the subscription. Android's purchase record names the subscription but not the base plan, so the SDK can only look up `pro`. With the union, nobody who paid loses access; a customer on a cheaper base plan may see the richer plan's entitlements for at most a day, and only while the server is down. RevenueCat's sample mapping uses the first base plan's entitlements instead.
- **App Store billing plans** (iOS 26.4 monthly plans with a 12-month commitment): FullRevenue reads Apple's [`billingPlanType`](https://developer.apple.com/documentation/appstoreserverapi/billingplantype) on every StoreKit 2 transaction, App Store Server API response and App Store notification. `MONTHLY` is recorded as product plan `monthly`, so a purchase of `pro_annual` on the monthly plan unlocks the entitlements of `pro_annual:monthly` online, as iOS does offline. Up-front billing, or a purchase from before iOS 26.4, matches `pro_annual` and `pro_annual:upFront`. Customer info reports `product_plan_identifier: "monthly"` for those purchases.
- **Monthly plans are covered offline without extra products.** iOS looks a monthly-plan purchase up as `pro_annual:monthly`, so the mapping gives every App Store subscription a `pro_annual:monthly` key with the bare product's entitlements. If you also store `pro_annual:monthly` in the catalog, that key carries both products' entitlements, matching what the server grants online.
- **Archived products** still map, so earlier buyers keep access. **Archived entitlements** unlock nothing, online or offline.
- **Consumables** are left out: they never unlock an entitlement.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> https://up.vocostar.com/v1/product_entitlement_mapping</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">GOOGLE_APP_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">product_entitlement_mapping</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">pro:monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">product_identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">base_plan_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">entitlements</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">pro:annual</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">product_identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">base_plan_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">annual</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">entitlements</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">cloud_sync</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">product_identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">base_plan_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">entitlements</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">cloud_sync</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

A secret key with no `X-Platform` header gets the whole project. Reference: [SDK endpoints](/docs/api/sdk-endpoints#product-to-entitlement-mapping-offline-entitlements).

## When offline entitlements do not apply<a class="h-anchor" href="#when-offline-entitlements-do-not-apply" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-offline-entitlements-do-not-apply}
These limits are the SDKs' own:
- The app completes purchases itself (observer mode, `purchasesAreCompletedBy = .myApp`).
- The Test Store, and iOS before 15.
- A pending consumable on iOS, or any active one-time purchase on Android: the SDK returns an error instead.
- A network error with no answer at all. Only a 5xx counts as "server down".

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Concepts: subscriptions and events](/docs/concepts/subscriptions-and-events)
- [Going to production](/docs/guides/going-to-production)
- [Win-back offers](/docs/guides/win-back-offers)
