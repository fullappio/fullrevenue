+++
title = "Stripe | FullRevenue Docs"
description = "Create a Stripe app, save a restricted API key and a webhook signing secret from your own Stripe account, post each new subscription or Checkout Session to\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "stripe"
path = "/docs/guides/stripe"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I track Stripe subscriptions from my own Stripe account in FullRevenue? {#how-do-i-track-stripe-subscriptions-from-my-own-stripe-account-in-fullrevenue}

Four steps: create a Stripe app in FullRevenue, save a **restricted API key** from your Stripe account, add a **webhook endpoint** in Stripe and save its signing secret, then have your backend **post each purchase** to `POST /v1/receipts`. Customers who pay on your website then get the same entitlements in your apps when they use the same app user ID. For this, FullRevenue only reads from Stripe: it never charges, refunds or changes anything there.

**No checkout of your own?** FullRevenue can host one on the same Stripe app: purchase links, funnels and redemption links, with products, prices and coupons it creates in your account. That needs write permissions on the key. See [Sell on the web with Stripe](/docs/guides/web-billing).

## 1. Create the app<a class="h-anchor" href="#1-create-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-create-the-app}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner (Web)","type":"stripe"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

The app's public key starts with `strp_`. Create its products with `store_identifier` set to the **Stripe product ID** (`prod_…`). To sell several prices of one Stripe product as separate products, use the **price ID** (`price_…`) instead; a price ID wins over its product ID. See [Products and entitlements](/docs/concepts/products-and-entitlements).

## 2. Connect your Stripe account<a class="h-anchor" href="#2-connect-your-stripe-account" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-connect-your-stripe-account}
Save a restricted key, then add the webhook endpoint in step 3. **On FullRevenue Cloud this is the only way today:** Connect with Stripe is not available there yet, so its button is greyed out. On a self-hosted server with a Stripe Connect platform, you can instead select **Connect with Stripe** on the app's page and skip to step 4. See [Connect with Stripe](/docs/guides/stripe-connect).

### Save a restricted API key<a class="h-anchor" href="#save-a-restricted-api-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#save-a-restricted-api-key}
1. In the [Stripe Dashboard → Developers → API keys](https://dashboard.stripe.com/apikeys/create), click **Create restricted key**.
2. Give it **Read** access to Subscriptions, Invoices, Checkout Sessions, Charges, Customers, Products and Prices. Leave everything else at None. For [web billing](/docs/guides/web-billing#1-connect-stripe), give Products, Prices, Checkout Sessions, Coupons and Promotion Codes **Write** instead.
3. In the dashboard, open the app → **Stripe account**, paste it under **Or use a restricted key** and click **Check credentials**. FullRevenue lists one subscription and one Checkout Session: a wrong key says so, and a key without a permission names the one it lacks.

With the API:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"stripe":{"stripe_secret_key":"rk_live_…"}}</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID/actions/verify_credentials</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

A publishable key (`pk_…`) is refused. Using a Stripe Connect platform key for one connected account? Also save `stripe_account_id` (`acct_…`); FullRevenue sends it as `Stripe-Account`.

**Test mode.** The key decides the environment: a test-mode key (`rk_test_…`) or a [Stripe sandbox](https://docs.stripe.com/sandboxes) records sandbox data, kept out of production numbers. Use one Stripe app per Stripe account, mode or sandbox, as [RevenueCat recommends](https://www.revenuecat.com/docs/web/integrations/stripe) too.

## 3. Add the webhook endpoint<a class="h-anchor" href="#3-add-the-webhook-endpoint" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-add-the-webhook-endpoint}
1. Copy the app's webhook URL, `https://fullrevenue.example.com/v1/notifications/stripe/{app_id}`, from the dashboard or from `store_settings` (`notification_url`).
2. In the [Stripe Dashboard → Developers → Webhooks](https://dashboard.stripe.com/webhooks/create), add an endpoint with that URL and these events: `customer.subscription.created`, `customer.subscription.updated`, `customer.subscription.deleted`, `customer.subscription.paused`, `customer.subscription.resumed`, `invoice.paid`, `invoice.payment_failed`, `invoice.updated`, `charge.refunded`, `checkout.session.completed`. Other events are accepted and ignored. For [web billing](/docs/guides/web-billing), `checkout.session.completed` also records purchases from FullRevenue's hosted checkout, and `checkout.session.async_payment_succeeded` records the ones paid with delayed methods.
3. Reveal the endpoint's **Signing secret** (`whsec_…`) and paste it on the app page, or save it as `stripe_webhook_secret`.

Every event must carry a valid `Stripe-Signature`: FullRevenue computes the HMAC-SHA256 of `"<t>.<body>"` with the signing secret, the way [Stripe documents it](https://docs.stripe.com/webhooks#verify-manually), and refuses a timestamp more than 5 minutes off. A missing secret or a bad signature answers 400. Each event is stored once (by event ID), copied to `notification_forward_url` when set, and applied by reading the subscription from Stripe again, so events arriving out of order cannot roll a subscription back. Temporary failures answer 500, and Stripe retries.

## 4. Post each purchase from your backend<a class="h-anchor" href="#4-post-each-purchase-from-your-backend" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#4-post-each-purchase-from-your-backend}
After Stripe confirms a purchase (`customer.subscription.created` or `checkout.session.completed`), post its subscription ID or Checkout Session ID with the customer's app user ID:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v1/receipts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer strp_…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">X-Platform: stripe</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_user_id":"user_123","fetch_token":"sub_1Abc…"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

- A **subscription ID** (`sub_…`) records the subscription.
- A **Checkout Session ID** (`cs_…`) records the session's subscription, or, for a payment-mode session, each line item as a one-time purchase (consumable or not, by your catalog). One-time purchases need a Checkout Session.
- The answer is the customer's [customer info](/docs/concepts/customers-and-app-user-ids). Posting the same ID again changes nothing.
- **400** (code 7103) means it can never succeed: an unknown ID, an expired session, a subscription whose first payment never completed. **5xx** (code 7101) means try again later: Stripe was unavailable, the key was rejected, or the first invoice is not paid yet.

### When a subscription counts<a class="h-anchor" href="#when-a-subscription-counts" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-a-subscription-counts}
By default a subscription counts once its latest invoice is **paid**. Set `register_on` to `invoice_created` (on the app page: "When the invoice is created") to grant access while the first invoice is still open, as RevenueCat's ["Subscription purchase recognition"](https://www.revenuecat.com/docs/web/integrations/stripe/track-external-purchases) setting does.

### Purchases you never posted<a class="h-anchor" href="#purchases-you-never-posted" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#purchases-you-never-posted}
Turn on **Track new purchases from server-to-server notifications** to record subscriptions and Checkout purchases that FullRevenue first hears about from a webhook. The customer is found by `app_user_id_source`:
- `metadata` (default): the metadata key `app_user_id_metadata_key` (default `app_user_id`) on the Checkout Session or the subscription. Set it in both when a session creates a subscription.
- `customer_id`: the Stripe customer ID becomes the app user ID.
- `anonymous`: an anonymous ID.

## How Stripe states map to events<a class="h-anchor" href="#how-stripe-states-map-to-events" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-stripe-states-map-to-events}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What Stripe reports</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td>An active subscription with a paid invoice</td>
<td><code>INITIAL_PURCHASE</code> (<code>TRIAL</code> while <code>trialing</code>, at price 0)</td>
</tr>
<tr>
<td>A new paid invoice for the next period</td>
<td><code>RENEWAL</code> (with <code>is_trial_conversion</code> after a trial)</td>
</tr>
<tr>
<td><code>cancel_at_period_end</code> or a future <code>cancel_at</code>; undone</td>
<td><code>CANCELLATION</code> (<code>UNSUBSCRIBE</code>); <code>UNCANCELLATION</code></td>
</tr>
<tr>
<td><code>past_due</code>: the renewal invoice failed</td>
<td><code>BILLING_ISSUE</code>, <code>CANCELLATION</code> (<code>BILLING_ERROR</code>); access to the end of the paid period, grace until Stripe's next payment attempt</td>
</tr>
<tr>
<td>Paid after <code>past_due</code></td>
<td><code>RENEWAL</code></td>
</tr>
<tr>
<td><code>unpaid</code>, or retries run out</td>
<td><code>EXPIRATION</code> (<code>BILLING_ERROR</code>)</td>
</tr>
<tr>
<td><code>canceled</code> (<code>customer.subscription.deleted</code>)</td>
<td><code>CANCELLATION</code> if not seen before, then <code>EXPIRATION</code> at <code>ended_at</code></td>
</tr>
<tr>
<td><code>pause_collection</code> with <code>resumes_at</code></td>
<td><code>SUBSCRIPTION_PAUSED</code></td>
</tr>
<tr>
<td>Another price or product on the subscription</td>
<td><code>PRODUCT_CHANGE</code>; a proration invoice in the middle of a period is not a renewal and adds no revenue</td>
</tr>
<tr>
<td><code>charge.refunded</code> in full for the latest period</td>
<td><code>CANCELLATION</code> (<code>CUSTOMER_SUPPORT</code>), a negative transaction, and access ends at the refund. A later paid period is a <code>RENEWAL</code></td>
</tr>
<tr>
<td>A payment-mode Checkout Session</td>
<td><code>NON_RENEWING_PURCHASE</code>; a full refund is <code>CANCELLATION</code> (<code>CUSTOMER_SUPPORT</code>)</td>
</tr>
</tbody>
</table></div>

Webhooks report `store: STRIPE` with no store commission. Revenue is what each invoice charged (`amount_paid`), so coupons show in revenue; it is converted to USD at the period start's rate. Zero-decimal currencies such as JPY are not divided by 100.

Both Stripe API shapes work: before 2025-03-31 (period fields on the subscription, `invoice.subscription`) and after (period fields on the subscription item, `invoice.parent.subscription_details`).

## Not supported yet<a class="h-anchor" href="#not-supported-yet" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#not-supported-yet}
- Subscription schedules, metered and tiered prices, and subscriptions with several items.
- A scheduled re-check without webhooks: without the webhook endpoint, a cancellation shows only when your backend posts the subscription again.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Connect with Stripe](/docs/guides/stripe-connect): link your account without a restricted key
- [Payment recovery](/docs/guides/payment-recovery): email customers whose renewal failed a link to the Stripe customer portal
- [Sell on the web with Stripe](/docs/guides/web-billing): hosted checkout, purchase links, funnels and redemption links
- [Webhooks out of FullRevenue](/docs/guides/webhooks)
- [Sandbox and production](/docs/concepts/sandbox)
- [SDK endpoints: POST /v1/receipts](/docs/api/sdk-endpoints)
- [REST API v2](/docs/api/rest-v2)
