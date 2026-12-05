+++
title = "How do I track Paddle Billing purchases in FullRevenue? | FullRevenue"
description = "Create a Paddle app with your Paddle API key, let FullRevenue add its notification destination in Paddle, import your prices, and post each Paddle subscription or\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "paddle"
path = "/docs/guides/paddle"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I track Paddle Billing purchases in FullRevenue? {#how-do-i-track-paddle-billing-purchases-in-fullrevenue}

Four steps: create a Paddle app with a Paddle **API key**, click **Apply in Paddle** so Paddle sends its notifications to FullRevenue, import your **prices** as products, and post each purchase from your backend. Paddle is the merchant of record, so it handles tax; FullRevenue reads every subscription, transaction and refund from your own Paddle account with your key and unlocks the same entitlements as your App Store and Google Play purchases. It works like [RevenueCat's Paddle integration](https://www.revenuecat.com/docs/web/integrations/paddle).

## 1. Create the app and save the API key<a class="h-anchor" href="#1-create-the-app-and-save-the-api-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-create-the-app-and-save-the-api-key}
1. In Paddle, open **Developer tools → Authentication** and create an API key. Use the sandbox dashboard for a sandbox key.
2. Give it **Read** access to Subscriptions, Transactions, Adjustments, Customers, Products and Prices, and **Write** access to Notification settings (for Apply in Paddle) and Customer portal sessions (for management links). Set no expiry: Paddle keys expire after 90 days by default.
3. In the dashboard, **Apps → Add app → Paddle**, paste the key and click **Check credentials**.

With the API:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner Web","type":"paddle","paddle":{"paddle_api_key":"pdl_live_apikey_…"}}</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID/actions/verify_credentials</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

- The key decides the environment: `pdl_sdbx_apikey_…` records **sandbox** purchases, `pdl_live_apikey_…` production ones. A key made before May 2025 (50 characters) carries no environment; set `paddle_is_sandbox` for a sandbox one. Use one Paddle app per Paddle account.
- The key is sealed on the server and never returned; the app page shows only its environment and last four characters.
- The check calls Paddle's event types, then reads one product and one subscription. Paddle answers 403 for a wrong, revoked or other-environment key, and names the permission a key lacks.

## 2. Apply in Paddle<a class="h-anchor" href="#2-apply-in-paddle" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-apply-in-paddle}
On the app page, **Paddle notifications → Apply in Paddle** creates a notification destination in your Paddle account that sends the subscription, transaction and adjustment events to `https://<your server>/v1/notifications/paddle/{app_id}`, and saves its secret key. Clicking it again updates the same destination.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID/actions/apply_notification_settings</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

To set it up by hand instead, create a destination with that URL and the events listed on the app page, then paste its **secret key** (`pdl_ntfset_…`) into the app's settings.

Every notification must carry a valid `Paddle-Signature`: an HMAC-SHA256 of `"<ts>:<raw body>"` with the secret key, within 5 minutes. Anything else gets 400 and changes nothing. Paddle's simulated events are accepted, show as received and change nothing.

Notifications are optional for subscriptions, which you post anyway, but needed for refunds of one-time purchases.

## 3. Import your prices<a class="h-anchor" href="#3-import-your-prices" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-import-your-prices}
A FullRevenue product of a Paddle app is a **Paddle price** (`pri_…`), as in RevenueCat. **Import products** lists every active price with its product's name, as a subscription with the billing cycle's duration or as a one-time product, and attaches them to entitlements you pick. A catalog product made with the Paddle product id (`pro_…`) also matches when no product has the price id.

## 4. Post purchases from your backend<a class="h-anchor" href="#4-post-purchases-from-your-backend" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#4-post-purchases-from-your-backend}
After Paddle's `transaction.completed`, post the subscription id or the transaction id with the customer's app user ID and the Paddle app's public key (`pdl_…`):

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v1/receipts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer pdl_…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">X-Platform: paddle</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_user_id":"user_123","fetch_token":"sub_01h…"}</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-comment);font-style:italic">   # or "txn_01h…"</span></span></code></pre></div>

- A transaction of a subscription is recorded as that subscription; a transaction without one is a one-time purchase.
- A checkout that is not finished (`draft` or `ready`) answers **503**, so post it again later. An unknown id answers **400**.
- Also put the app user ID into the checkout's `customData` (for example `{ "app_user_id": "user_123" }`). With **Track new purchases from server-to-server notifications** on, a purchase first seen in a notification is given to that app user ID (the key is set under **Purchases first seen in a notification**), or to an anonymous ID.

## What each Paddle event does<a class="h-anchor" href="#what-each-paddle-event-does" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-each-paddle-event-does}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Paddle</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td>First paid transaction (or a trial)</td>
<td>INITIAL_PURCHASE</td>
</tr>
<tr>
<td>A renewal transaction completed</td>
<td>RENEWAL (<code>is_trial_conversion</code> after a trial)</td>
</tr>
<tr>
<td>Cancel scheduled (<code>scheduled_change.action: cancel</code>), taken back</td>
<td>CANCELLATION, UNCANCELLATION</td>
</tr>
<tr>
<td>Renewal payment failed (<code>past_due</code>)</td>
<td>BILLING_ISSUE; access continues for a 30-day grace period, as RevenueCat shows</td>
</tr>
<tr>
<td>Canceled</td>
<td>EXPIRATION (BILLING_ERROR when the last renewal was never paid)</td>
</tr>
<tr>
<td>Paused with a resume date, resumed</td>
<td>SUBSCRIPTION_PAUSED, RENEWAL</td>
</tr>
<tr>
<td>The subscription's price changed</td>
<td>PRODUCT_CHANGE</td>
</tr>
<tr>
<td>Approved full refund or chargeback</td>
<td>CANCELLATION (CUSTOMER_SUPPORT), access ends</td>
</tr>
</tbody>
</table></div>

Webhooks report `store: PADDLE`. Take-home estimates use Paddle's standard 5% fee (the 50¢ per transaction is not included). The v2 [authenticated management URL](/docs/api/rest-v2) of a Paddle subscription is a short-lived Paddle customer portal link.
