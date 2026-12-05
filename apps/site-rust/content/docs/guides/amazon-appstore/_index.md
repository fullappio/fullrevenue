+++
title = "How do I connect the Amazon Appstore to FullRevenue? | FullRevenue Docs"
description = "Create an Amazon app with your package name, save the Amazon shared key so FullRevenue can check receipts with Amazon's Receipt Verification Service, and add\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "amazon-appstore"
path = "/docs/guides/amazon-appstore"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I connect the Amazon Appstore to FullRevenue? {#how-do-i-connect-the-amazon-appstore-to-fullrevenue}

Three steps: create an Amazon Appstore app in FullRevenue with your package name, save the **shared key** from the Amazon Developer Console, and add FullRevenue's URL as a **Real-time Notifications** endpoint. Your Android app keeps using the RevenueCat Android SDK built for Amazon; only its proxy URL changes. The dashboard's app page shows the same steps and checks each one.

## 1. Create the app<a class="h-anchor" href="#1-create-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-create-the-app}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner (Fire)","type":"amazon","amazon":{"package_name":"com.example.scanner"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

The app's public SDK key starts with `amzn_`. Create its products with `store_identifier` set to the **term SKU** for subscriptions (for example `pro.monthly`, the SKU of one subscription term) and the SKU for consumables and entitlements. See [Products and entitlements](/docs/concepts/products-and-entitlements).

In your app, configure the SDK for Amazon with this key and the proxy URL:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"https://up.vocostar.com"</span><span style="color:var(--code-fg)">)   </span><span style="color:var(--code-comment);font-style:italic">// or your own server</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-fg)">(AmazonConfiguration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-keyword)">this</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-string)">"amzn_…"</span><span style="color:var(--code-fg)">).</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">())</span></span></code></pre></div>

## 2. Save the shared key<a class="h-anchor" href="#2-save-the-shared-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-save-the-shared-key}
FullRevenue sends every receipt to Amazon's [Receipt Verification Service](https://developer.amazon.com/docs/in-app-purchasing/iap-rvs-for-android-apps.html) (RVS) with your shared key. RVS is the only source of dates and state: what the device posts is never trusted for those.

1. Sign in to the [Amazon Developer Console → Settings → Identity](https://developer.amazon.com/settings/console/sdk/shared-key) and copy the **Shared Key**.
2. In the dashboard, open the app → **Amazon shared key**, paste it and click **Check credentials**. FullRevenue asks RVS about a made-up receipt: Amazon answers 496 for a wrong key, so a wrong key shows up here, not on a customer's purchase.

With the API:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"amazon":{"shared_secret":"&#x3C;your shared key>"}}</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID/actions/verify_credentials</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

### What the SDK sees<a class="h-anchor" href="#what-the-sdk-sees" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-sdk-sees}
- The SDK first asks `GET /v1/receipts/amazon/{store_user_id}/{receipt_id}` for a subscription's term SKU, then posts the receipt to `POST /v1/receipts` with `fetch_token` = the receipt ID and `store_user_id` = the Amazon user ID.
- An unknown receipt or user answers **400** (code 7103), so the SDK stops trying.
- Amazon being down, throttling, a missing shared key or one Amazon rejects answer **5xx** (code 7101). The SDK keeps the purchase unfulfilled and retries, so nobody loses a purchase while you fix the key. A rejected key also marks the app's credentials as failing and sends an [alert email](/docs/guides/alerts).

## 3. Add the Real-time Notifications endpoint<a class="h-anchor" href="#3-add-the-real-time-notifications-endpoint" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-add-the-real-time-notifications-endpoint}
Amazon sends renewals, cancellations, grace periods, tier changes and refunds of one-time purchases through Amazon SNS.

1. Copy the app's notification URL, `https://fullrevenue.example.com/v1/notifications/amazon/{app_id}`, from the dashboard or from `GET /v2/projects/{project_id}/apps/{app_id}/store_settings` (`notification_url`).
2. In the [Amazon Appstore Console](https://developer.amazon.com/apps-and-games/console/apps/list.html), open your app → **App Services** → **Real-time Notifications**, expand **Add an Endpoint**, paste the URL and click **Submit**.
3. FullRevenue confirms the SNS subscription by itself, and the console shows **Verified** within seconds. The app's notification status turns **Ready**.

For each message FullRevenue:
- checks the **SNS signature**: the signing certificate must come from an `sns.<region>.amazonaws.com` HTTPS URL, and the message must verify with it (SignatureVersion 1 or 2). Anything else gets 400 and changes nothing;
- stores the raw message once (by SNS message ID) and copies it to `notification_forward_url` when set;
- reads the receipt again from RVS with the notification's Amazon user ID and applies what Amazon says.

Optionally, pin the SNS topic so messages from any other topic are refused. Copy the `TopicArn` of the first notification (it is in the stored message) into **SNS topic ARN** on the app page, or with the API: `{"amazon":{"sns_topic_arn":"arn:aws:sns:us-east-1:…"}}`.

Notifications about a receipt FullRevenue has never seen answer 200 and are ignored, unless **Track new purchases from server-to-server notifications** is on. Amazon's notifications carry no app user ID, so such a purchase starts on an anonymous customer until the app posts its receipt.

## How Amazon states map to events<a class="h-anchor" href="#how-amazon-states-map-to-events" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-amazon-states-map-to-events}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What Amazon reports</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td>A new subscription receipt</td>
<td><code>INITIAL_PURCHASE</code> (<code>TRIAL</code> while <code>freeTrialEndDate</code> is ahead, <code>INTRO</code> during an introductory promotion)</td>
</tr>
<tr>
<td><code>renewalDate</code> moved one term later</td>
<td><code>RENEWAL</code> (with <code>is_trial_conversion</code> after a trial)</td>
</tr>
<tr>
<td>Auto-renew off, or back on</td>
<td><code>CANCELLATION</code> (<code>UNSUBSCRIBE</code>), <code>UNCANCELLATION</code></td>
</tr>
<tr>
<td>A grace period</td>
<td><code>BILLING_ISSUE</code> and <code>CANCELLATION</code> (<code>BILLING_ERROR</code>); access continues to <code>gracePeriodEndDate</code></td>
</tr>
<tr>
<td><code>cancelDate</code> reached, or grace over</td>
<td><code>EXPIRATION</code></td>
</tr>
<tr>
<td>A deferred tier change (<code>deferredSku</code>)</td>
<td><code>PRODUCT_CHANGE</code> to the deferred SKU</td>
</tr>
<tr>
<td>An immediate tier change (new receipt, <code>cancelledReceiptId</code>)</td>
<td><code>INITIAL_PURCHASE</code> on the new receipt, <code>PRODUCT_CHANGE</code> on the old one</td>
</tr>
<tr>
<td>A consumable or entitlement bought</td>
<td><code>NON_RENEWING_PURCHASE</code></td>
</tr>
<tr>
<td>A consumable or entitlement cancelled (<code>*_CANCELLED</code>, or RVS answers 410)</td>
<td><code>CANCELLATION</code> (<code>CUSTOMER_SUPPORT</code>) with a negative price</td>
</tr>
</tbody>
</table></div>

Webhooks report `store: AMAZON`. Amazon has no subscription pause, and like RevenueCat, FullRevenue does not detect refunds of Amazon subscriptions ([RevenueCat: refunds](https://www.revenuecat.com/docs/subscription-guidance/refunds)).

## Sandbox<a class="h-anchor" href="#sandbox" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sandbox}
- Purchases from **Live App Testing** (`betaProduct`) and Amazon's test transactions (`testTransaction`) are sandbox data and stay out of production numbers.
- Receipts from **App Tester** exist only in RVS's cloud sandbox. When production RVS does not know a receipt, FullRevenue asks the cloud sandbox, and a receipt found there is sandbox data.
- Amazon's accelerated test timelines are not supported; event times follow real time ([RevenueCat: Amazon sandbox](https://www.revenuecat.com/docs/test-and-launch/sandbox/amazon-store-sandbox-testing) has the same limit).

## Prices<a class="h-anchor" href="#prices" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#prices}
RVS has no price. The price and currency the SDK posts (the marketplace's local price) are saved with the purchase and converted to USD at the purchase date's rate. Renewals that arrive by notification keep the last known price.

## Small Business Accelerator Program<a class="h-anchor" href="#small-business-accelerator-program" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#small-business-accelerator-program}
Amazon keeps 20% instead of 30% while your app is in its [Small Business Accelerator Program](https://developer.amazon.com/apps-and-games/blogs/2021/06/small-business-accelerator-program). In the dashboard, open the app and use **More settings → Amazon Small Business Accelerator Program**: turn on **Enrolled** and set the entry and exit dates. With the API, send `{"amazon":{"small_business_accelerator":{"enrolled":true,"periods":[{"entry_date":"2024-01-01","exit_date":null}]}}}` to `POST /v2/projects/{project_id}/apps/{app_id}`. Proceeds for purchases inside the dates use 20%, in charts, metrics, exports and new webhook events.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Android SDK guide](/docs/sdks/android)
- [Store notifications not arriving](/docs/help/store-notifications-not-arriving)
- [SDK endpoints: Amazon receipt details](/docs/api/sdk-endpoints)
- [REST API v2](/docs/api/rest-v2)
