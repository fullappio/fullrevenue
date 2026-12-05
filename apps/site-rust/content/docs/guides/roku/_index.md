+++
title = "How do I connect a Roku channel to FullRevenue? | FullRevenue Docs"
description = "Create a Roku app with your Roku Pay API key and channel ID, point RevenueCat's Roku SDK at FullRevenue, and set FullRevenue's URL as the Roku Pay push notification URL\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "roku"
path = "/docs/guides/roku"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I connect a Roku channel to FullRevenue? {#how-do-i-connect-a-roku-channel-to-fullrevenue}

Three steps: create a Roku app with your **Roku Pay API key** and **channel ID**, set the Roku SDK's `proxyUrl` to FullRevenue, and set FullRevenue's URL as the **push notification URL** in the Roku developer dashboard. Your channel keeps using [RevenueCat's Roku SDK](https://github.com/RevenueCat/purchases-roku) unchanged; FullRevenue checks every purchase with Roku Pay's web services, as [RevenueCat does](https://www.revenuecat.com/docs/getting-started/installation/roku).

## 1. Create the app<a class="h-anchor" href="#1-create-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-create-the-app}
1. In the [Roku developer dashboard → Roku Pay web services](https://developer.roku.com/rpay-web-services), copy the **API key**.
2. In the dashboard, **Apps → Add app → Roku**, paste the key, click **Check credentials**, and add the channel ID and name from your channel's page.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner TV","type":"roku","roku":{"roku_api_key":"&#x3C;your Roku Pay API key>","roku_channel_id":"123456","roku_channel_name":"Scanner"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

- The key is sealed and never returned. The check validates a made-up transaction: Roku answers `UNAUTHORIZED` for a wrong key.
- Create products with `store_identifier` set to each product's **code** from the Roku dashboard. Roku has no API that lists a channel's products, so they cannot be imported.

## 2. Point the SDK at FullRevenue<a class="h-anchor" href="#2-point-the-sdk-at-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-point-the-sdk-at-fullrevenue}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="plaintext"><code><span class="line"><span>Purchases().configure({</span></span>&#10;<span class="line"><span>    apiKey: "roku_…",</span></span>&#10;<span class="line"><span>    proxyUrl: "https://up.vocostar.com/v1/"   ' or your own server, ending in /v1/</span></span>&#10;<span class="line"><span>})</span></span></code></pre></div>

The SDK posts each purchase to `POST /v1/receipts` with the Roku transaction id as `fetch_token`. FullRevenue validates it with `validate-transaction` and takes the price and currency from Roku, because the SDK sends a formatted price and no currency.

- **Sandbox:** a sideloaded (developer) channel sends `X-Is-Sandbox: true` and its purchases are sandbox; beta and published channels are production, even for test users who pay nothing. This is RevenueCat's rule.
- An unknown transaction answers **400**; Roku being down or a rejected key answers **5xx**, so the SDK can try again, and a rejected key marks the app's credentials as failing.

## 3. Set the push notification URL<a class="h-anchor" href="#3-set-the-push-notification-url" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-set-the-push-notification-url}
1. Copy the app's URL, `https://<your server>/v1/notifications/roku/{app_id}`, from the app page.
2. In **Roku Pay web services**, set it as the **Push notification URL**. Roku has one URL per developer account: pushes for your other channels go to the project's Roku app with that channel ID.

Every push is a JWT signed by Roku; FullRevenue checks it with Roku's published keys (the test key set for the dashboard's test endpoint), stores it once, validates its transaction again and applies what Roku says. A push that is not signed by Roku gets 400.

## What each Roku push does<a class="h-anchor" href="#what-each-roku-push-does" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-each-roku-push-does}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Roku</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>Sale</code> (first)</td>
<td>INITIAL_PURCHASE (TRIAL for a free trial)</td>
</tr>
<tr>
<td><code>Sale</code> (renewal), <code>GraceRecovered</code>, <code>OnHoldRecovered</code></td>
<td>RENEWAL</td>
</tr>
<tr>
<td><code>GraceInitiated</code></td>
<td>BILLING_ISSUE; access continues 3 days</td>
</tr>
<tr>
<td><code>OnHoldInitiated</code></td>
<td>Access ends: EXPIRATION (BILLING_ERROR)</td>
</tr>
<tr>
<td><code>Cancellation</code>, <code>Resubscribe</code></td>
<td>CANCELLATION, UNCANCELLATION</td>
</tr>
<tr>
<td><code>Refund</code></td>
<td>CANCELLATION (CUSTOMER_SUPPORT), access ends</td>
</tr>
<tr>
<td><code>UpgradeSale</code></td>
<td>A new subscription for the same customer; the old one is cancelled and expires</td>
</tr>
<tr>
<td><code>DowngradeSale</code></td>
<td>The current plan does not renew; the downgraded plan starts when Roku charges it</td>
</tr>
<tr>
<td><code>Credit</code>, chargebacks</td>
<td>Stored, no change</td>
</tr>
</tbody>
</table></div>

RevenueCat lists PRODUCT_CHANGE, REFUND_REVERSED and SUBSCRIPTION_PAUSED as not supported for Roku, and so does FullRevenue. Roku never sends "expired": the subscription expires when its date passes. Webhooks report `store: ROKU`; take-home estimates use Roku Pay's standard 20% share.
