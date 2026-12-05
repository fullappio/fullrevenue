+++
title = "How do I give discounts at web checkout? | FullRevenue Docs"
description = "Web discounts use RevenueCat's v2 discount fields and operations. Each discount is a Stripe coupon and each code a Stripe promotion code in your own account."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "web-discounts"
path = "/docs/guides/web-discounts"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I give discounts at web checkout? {#how-do-i-give-discounts-at-web-checkout}

Create a **web discount**. It takes a percentage or a fixed amount off the first payment, every payment for some months, or every payment. Buyers use it in two ways: they type a **code** on a [purchase link](/docs/guides/purchase-links) or a [funnel](/docs/guides/funnels), or the page applies it **automatically**. FullRevenue creates each discount as a **Stripe coupon** and each code as a **Stripe promotion code** in your own Stripe account, so the discount shows on Stripe Checkout, the invoices and the receipts.

In the dashboard: **Product catalog → Web discounts → Create discount**. With the API, use RevenueCat's v2 discount operations, which FullRevenue implements with the same fields and answers.

## Discount fields<a class="h-anchor" href="#discount-fields" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#discount-fields}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>Values</th>
<th>Stripe coupon</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>identifier</code></td>
<td>Your id, unique in the project. Letters, digits, <code>_ . -</code></td>
<td><code>metadata.fullrevenue_identifier</code></td>
</tr>
<tr>
<td><code>customer_facing_name</code></td>
<td>What buyers see, such as "Spring sale"</td>
<td><code>name</code> (first 40 characters)</td>
</tr>
<tr>
<td><code>type</code></td>
<td><code>percentage</code> or <code>fixed_amount</code></td>
<td></td>
</tr>
<tr>
<td><code>percentage</code></td>
<td>1 to 100, for <code>percentage</code></td>
<td><code>percent_off</code></td>
</tr>
<tr>
<td><code>fixed_amounts</code></td>
<td>Amount off per currency, for <code>fixed_amount</code>: <code>{"USD":{"currency":"USD","amount":5}}</code></td>
<td><code>amount_off</code> and <code>currency</code> for USD (or else the first currency in alphabetical order), <code>currency_options</code> for the others</td>
</tr>
<tr>
<td><code>duration_mode</code></td>
<td><code>one_time</code>, <code>time_window</code> or <code>forever</code></td>
<td><code>duration</code>: <code>once</code>, <code>repeating</code>, <code>forever</code></td>
</tr>
<tr>
<td><code>time_window</code></td>
<td>For <code>time_window</code>: whole months or years, <code>P1M</code> to <code>P3Y</code></td>
<td><code>duration_in_months</code></td>
</tr>
<tr>
<td><code>eligibility</code></td>
<td><code>everyone</code>, <code>never_purchased</code>, <code>never_subscribed</code>, <code>never_subscribed_to_the_same_product</code></td>
<td>Checked by FullRevenue</td>
</tr>
<tr>
<td><code>product_identifiers</code></td>
<td>The plans it applies to: a web product's store identifier (its Stripe price id) or its FullRevenue product id (<code>prod…</code>). Empty: every plan</td>
<td><code>applies_to.products</code></td>
</tr>
<tr>
<td><code>max_redemptions</code></td>
<td>FullRevenue addition. Paid checkouts it may be used in, across all codes</td>
<td><code>max_redemptions</code></td>
</tr>
<tr>
<td><code>expires_at</code></td>
<td>FullRevenue addition. The last moment it works, in epoch milliseconds</td>
<td><code>redeem_by</code> (and <code>expires_at</code> on each promotion code)</td>
</tr>
</tbody>
</table></div>

These are the field names of [RevenueCat's v2 discount operations](https://www.revenuecat.com/docs/api-v2), so existing scripts keep working. RevenueCat's `Discount` answer has no room for `max_redemptions` and `expires_at`, so read them back with the extension `GET /v2/projects/{project_id}/web_discounts`.

A fixed amount only applies to payments in the currencies it lists. A plan in another currency refuses it. Stripe repeats a coupon by whole months, so `time_window` accepts months and years only, up to 36 months.

## Create a discount and its codes<a class="h-anchor" href="#create-a-discount-and-its-codes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#create-a-discount-and-its-codes}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/discounts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"identifier":"spring20","customer_facing_name":"Spring sale","type":"percentage","percentage":20,"duration_mode":"time_window","time_window":"P3M","eligibility":"everyone","max_redemptions":100}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">discount</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">disc5k2m9q4x7a1b3c</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">spring20</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">customer_facing_name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Spring sale</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">duration_mode</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">time_window</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">eligibility</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">everyone</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">time_window</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">P3M</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">disabled_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">percentage</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">percentage</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">20</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">updated_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>

FullRevenue creates the coupon in every Stripe app of the project that has a key. Then add codes. Each becomes a Stripe promotion code:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/discounts/disc5k2m9q4x7a1b3c/discount_codes</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"codes":["SPRING20","friends"]}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">discount_code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">SPRING20</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">},{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">discount_code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">friends</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">}]</span></span></code></pre></div>

Codes use letters, digits, `_` and `-`. They are unique in the project and buyers can type them in any case: `spring20` works for `SPRING20`, and `spring20` cannot be added as a second code (409).

A fixed amount in two currencies:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/discounts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"identifier":"five_off","customer_facing_name":"$5 off","type":"fixed_amount","fixed_amounts":{"USD":{"currency":"USD","amount":5},"EUR":{"currency":"EUR","amount":4.5}},"duration_mode":"one_time","eligibility":"never_purchased"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

## Apply it without a code<a class="h-anchor" href="#apply-it-without-a-code" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#apply-it-without-a-code}
Set the discount as a purchase link's `discount_id`, or a funnel paywall step's `discount_id`. Every checkout from that page then gets the coupon. A buyer who types a code gets the code's discount instead.

## What checkout checks<a class="h-anchor" href="#what-checkout-checks" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-checkout-checks}
When a buyer types a code, the page checks it at once and shows the answer. Checkout checks again before it creates the Stripe Checkout Session:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Check</th>
<th>The buyer sees</th>
</tr>
</thead>
<tbody>
<tr>
<td>The code exists in the project</td>
<td>"This code is not valid."</td>
</tr>
<tr>
<td>The discount is enabled</td>
<td>"This code is no longer active."</td>
</tr>
<tr>
<td><code>expires_at</code> has not passed</td>
<td>"This code has expired."</td>
</tr>
<tr>
<td>Paid checkouts plus open checkouts are fewer than <code>max_redemptions</code></td>
<td>"This code has been used the maximum number of times."</td>
</tr>
<tr>
<td>The plan is in <code>product_identifiers</code> (when set)</td>
<td>"This code does not apply to this plan."</td>
</tr>
<tr>
<td>A fixed amount lists the plan's currency</td>
<td>"This code does not apply to payments in EUR."</td>
</tr>
<tr>
<td>The buyer is eligible</td>
<td>"This code is for new customers only."</td>
</tr>
</tbody>
</table></div>

**Eligibility** uses the purchase history of the buyer's app user id. `never_purchased` refuses anyone with any purchase. `never_subscribed` refuses anyone with a subscription. `never_subscribed_to_the_same_product` refuses anyone who had a subscription to the plan's product. An anonymous buyer (no `?app_user_id=`) has no history, so they are always eligible.

A valid code goes to Stripe as the session's promotion code; an automatic discount as its coupon. A use counts once the checkout is paid. The extension list shows `times_redeemed` per discount and per code.

**A capped discount cannot be overrun.** With `max_redemptions` set, each checkout that starts holds one use, and its Stripe Checkout page expires after 31 minutes. Buyers who start at the same moment cannot all take the last use. An abandoned checkout gives its use back once its page has expired.

## Edit, disable and delete<a class="h-anchor" href="#edit-disable-and-delete" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#edit-disable-and-delete}
Send only what changes:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> PATCH</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/discounts/disc5k2m9q4x7a1b3c</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"percentage":30}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

- **A new coupon replaces the old one.** Stripe coupons cannot change their amount or duration. So a change to `type`, `percentage`, `fixed_amounts`, `duration_mode`, `time_window`, `product_identifiers`, `max_redemptions` or `expires_at` creates a new coupon and new promotion codes for the same codes, and turns the old promotion codes off. The new coupon's Stripe `max_redemptions` is the uses that are left. Subscriptions that already use the old coupon keep it. A new name or eligibility changes nothing in Stripe.
- **Disable** (`POST …/discounts/{id}/actions/disable`) refuses the discount at checkout and turns its promotion codes off. **Enable** (`…/actions/enable`) turns them back on.
- **Delete a code** (`DELETE …/discount_codes/{code}`) turns its promotion code off.
- **Delete the discount** (`DELETE …/discounts/{id}`) turns its promotion codes off and deletes its coupons. Existing subscriptions keep their discount, as in Stripe.

When Stripe cannot be reached, a write answers 422 `store_error` with `retryable: true` and saves nothing, like the other store operations.

## See settings, uses and Stripe ids<a class="h-anchor" href="#see-settings-uses-and-stripe-ids" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#see-settings-uses-and-stripe-ids}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/web_discounts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">list</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">items</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">web_discount</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">disc5k2m9q4x7a1b3c</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">spring20</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">customer_facing_name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Spring sale</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">percentage</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">percentage</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">20</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">duration_mode</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">time_window</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">time_window</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">P3M</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">eligibility</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">everyone</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">disabled_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">label</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">20% off for 3 months</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">product_identifiers</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[],</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">max_redemptions</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">100</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">expires_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">times_redeemed</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">status</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">active</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">stripe</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">appstrp8k2m9q4</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">coupon_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Zx81kQ2p</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}],</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">codes</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">SPRING20</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">times_redeemed</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">stripe_promotion_codes</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">appstrp8k2m9q4</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">promo_1QxS0aKc8Hn4AbCd</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}}],</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">updated_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790800901115</span><span style="color:var(--code-punct)">}],</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">next_page</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">/v2/projects/proj18pzzkao/web_discounts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>

`status` is `active`, `disabled`, `expired` or `used_up`. `label` is how checkout describes it.

## All operations<a class="h-anchor" href="#all-operations" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#all-operations}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Operation</th>
<th>Path</th>
</tr>
</thead>
<tbody>
<tr>
<td>List, create</td>
<td><code>GET</code>, <code>POST /v2/projects/{project_id}/discounts</code></td>
</tr>
<tr>
<td>Get, update, delete</td>
<td><code>GET</code>, <code>PATCH</code>, <code>DELETE /v2/projects/{project_id}/discounts/{discount_id}</code></td>
</tr>
<tr>
<td>Enable, disable</td>
<td><code>POST …/discounts/{discount_id}/actions/enable</code>, <code>…/actions/disable</code></td>
</tr>
<tr>
<td>List codes, create codes</td>
<td><code>GET</code>, <code>POST …/discounts/{discount_id}/discount_codes</code></td>
</tr>
<tr>
<td>Delete a code</td>
<td><code>DELETE …/discounts/{discount_id}/discount_codes/{discount_code}</code></td>
</tr>
<tr>
<td>Settings, uses and Stripe ids (extension)</td>
<td><code>GET /v2/projects/{project_id}/web_discounts</code></td>
</tr>
</tbody>
</table></div>

Keys need `project_configuration:discounts:read` or `:read_write`. Reference: [REST API v2: Discounts](/docs/api/rest-v2#discounts).

Web discounts apply to FullRevenue's web checkout only. App Store and Google Play offers are set up in those stores: see [Win-back offers](/docs/guides/win-back-offers) for Apple's.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Sell on the web with Stripe](/docs/guides/web-billing)
- [Purchase links](/docs/guides/purchase-links) and [Funnels](/docs/guides/funnels)
