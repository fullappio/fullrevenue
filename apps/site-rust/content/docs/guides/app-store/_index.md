+++
title = "How do I connect the App Store to FullRevenue? | FullRevenue Docs"
description = "p8, key ID, issuer ID), then set FullRevenue's notification URL as the Server Notifications v2 URL in App Store Connect."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "app-store"
path = "/docs/guides/app-store"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I connect the App Store to FullRevenue? {#how-do-i-connect-the-app-store-to-fullrevenue}

Three steps: create an App Store app in FullRevenue with your bundle ID, give it an **In-App Purchase key** so it can ask Apple about purchases, and paste its **notification URL** into App Store Connect as the Version 2 server notification URL. The dashboard's app page walks you through the same steps and checks each one.

## 1. Create the app<a class="h-anchor" href="#1-create-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-create-the-app}
In the dashboard: **Apps → New app → App Store**, with your bundle ID. Or with the API:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner (iOS)","type":"app_store","app_store":{"bundle_id":"com.example.scanner"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

The answer holds the app's `id`. Its public SDK key (`appl_...`) is on the app's page, or at `GET /v2/projects/{project_id}/apps/{app_id}/public_api_keys`. Use type `mac_app_store` (key `mac_...`) for a separate Mac App Store app.

## 2. Add the In-App Purchase key<a class="h-anchor" href="#2-add-the-in-app-purchase-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-add-the-in-app-purchase-key}
FullRevenue uses this key to call Apple's App Store Server API: to confirm each StoreKit 2 purchase, read a customer's full history and renewal state (auto-renew, billing retry, grace period), and extend subscriptions.

1. Open [App Store Connect → Users and Access → Integrations → In-App Purchase](https://appstoreconnect.apple.com/access/integrations/api/subs).
2. Click **+**, name the key (for example FullRevenue) and click **Generate**.
3. Download the `.p8` file. Apple lets you download it only once.
4. Note the **Key ID** (10 characters) and the **Issuer ID** shown above the keys list.
5. In the dashboard, open the app → **In-app purchase key**, drop the `.p8` file, fill in the IDs and click **Check credentials**.

Or with the API. FullRevenue stores these under RevenueCat's field names and never returns them:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> "$(</span><span style="color:var(--code-function)">jq</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-constant)"> --rawfile</span><span style="color:var(--code-string)"> key AuthKey_ABC123DEFG.p8 </span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">{app_store: {subscription_private_key: $key, subscription_key_id: "ABC123DEFG", subscription_key_issuer: "57246542-96fe-1a63-e053-0824d011072a"}}</span><span style="color:var(--code-punct)">')"</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic"># Ask Apple whether the key works (one harmless API call).</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID/actions/verify_credentials</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">credentials_check</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">appugfw01uy</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">app_store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">status</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">valid</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">valid</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">message</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Apple accepted the in-app purchase key.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">checked_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790801342700</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">key_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">ABC123DEFG</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>

**Without the key**, FullRevenue still verifies StoreKit 2 signed transactions against Apple's root certificate, but it knows only what the device sent: no renewal state and no history. **StoreKit 1 receipts need the key.** Without it FullRevenue answers 500 with code 7234, so the SDK keeps the purchase and retries after you add the key. (For development only, the `allow_unsigned_receipts` setting accepts StoreKit 1 receipts without checking them. Anyone could forge such a receipt, so never turn it on in production.)

## 3. Send App Store Server Notifications to FullRevenue<a class="h-anchor" href="#3-send-app-store-server-notifications-to-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-send-app-store-server-notifications-to-fullrevenue}
Notifications tell FullRevenue about renewals, cancellations, billing problems and refunds when they happen, not only when the app next opens.

1. Copy the app's notification URL from the dashboard, or from the API. It looks like `https://fullrevenue.example.com/v1/notifications/apple/{app_id}`:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID/store_settings</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> |</span><span style="color:var(--code-function)"> jq</span><span style="color:var(--code-constant)"> -r</span><span style="color:var(--code-string)"> .notification_url</span></span></code></pre></div>Behind a reverse proxy, FullRevenue builds the URL from <code>X-Forwarded-Host</code> and <code>X-Forwarded-Proto</code>. Check that it shows your public HTTPS address. 2. In App Store Connect, open your app → <strong>App Information</strong> → <strong>App Store Server Notifications</strong>. 3. Paste the URL as both the <strong>Production Server URL</strong> and the <strong>Sandbox Server URL</strong>, and choose <strong>Version 2</strong>. 4. Make a sandbox purchase. The app's notification status turns <strong>Ready</strong> when the first notification about a known purchase is processed.

How FullRevenue answers Apple:
- **200** for every verified notification, including ones about purchases it has not seen. Those are stored, and applied only when **Track new purchases from server-to-server notifications** is on (`track_new_purchases`).
- **400** when the signature is invalid, or the notification is for another bundle ID (or another Apple app ID, when you set `app_apple_id`). App Store Connect shows these as failed. These are counted as rejected requests and never turn the app's status to failing, because anyone who knows the app ID can send one (any App Store payload Apple signed for another app included).
- **500** when FullRevenue itself fails. Apple retries.

Check the status any time: `GET /v2/projects/{project_id}/setup_health` lists each app's `notification_status` (`ready`, `failing`, `received` or `waiting`) and the last error. See [store notifications not arriving](/docs/help/store-notifications-not-arriving).

## Monthly billing plans (iOS 26.4)<a class="h-anchor" href="#monthly-billing-plans-ios-264" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#monthly-billing-plans-ios-264}
Apple lets a yearly subscription be paid monthly with a 12-month commitment. Each signed transaction names its plan in [`billingPlanType`](https://developer.apple.com/documentation/appstoreserverapi/billingplantype) (`MONTHLY` or `BILLED_UPFRONT`, App Store Server API 1.21). FullRevenue records `MONTHLY` as product plan `monthly`, the value the iOS SDK reports as `productPlanIdentifier`. A plain `pro_annual` matches monthly-plan purchases online and, through the SDK's offline entitlements, while FullRevenue is down. To give the monthly plan its own entitlements, add it as `productId:monthly` (for example `pro_annual:monthly`). See [offline entitlements](/docs/guides/offline-entitlements).

## Optional settings<a class="h-anchor" href="#optional-settings" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#optional-settings}
Set these in the app's `app_store` object with `POST /v2/projects/{project_id}/apps/{app_id}`, or in the dashboard under **More settings**:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>notification_forward_url</code></td>
<td>Copies each notification, byte for byte, to another URL, such as RevenueCat's during a <a href="/docs/migrate/dual-run">dual run</a>. <code>null</code> turns it off</td>
</tr>
<tr>
<td><code>track_new_purchases</code></td>
<td><code>true</code>: apply notifications about purchases FullRevenue has never seen. Useful during a migration</td>
</tr>
<tr>
<td><code>app_apple_id</code></td>
<td>Your app's Apple ID (a number). Production notifications for another app ID are refused</td>
</tr>
<tr>
<td><code>xcode_certificate</code></td>
<td>The StoreKit test certificate exported from Xcode (PEM). Lets FullRevenue accept purchases made with a StoreKit configuration file in the simulator. See <a href="/docs/guides/sandbox-testing">sandbox testing</a></td>
</tr>
<tr>
<td><code>allow_unsigned_receipts</code></td>
<td>Development only: accept StoreKit 1 receipts without the In-App Purchase key</td>
</tr>
<tr>
<td><code>app_store_connect_api_key</code>, <code>_id</code>, <code>_issuer</code>, <code>app_store_connect_vendor_number</code></td>
<td>A separate App Store Connect API key with the App Manager role. Used to <a href="/docs/guides/import-products">import your products</a> and to create products in App Store Connect (below)</td>
</tr>
<tr>
<td><code>shared_secret</code></td>
<td>The legacy app-specific shared secret. Stored but not used: FullRevenue does not call Apple's deprecated verifyReceipt endpoint</td>
</tr>
<tr>
<td><code>small_business_program</code></td>
<td>Your dates in Apple's Small Business Program (below). <code>null</code> removes them</td>
</tr>
</tbody>
</table></div>

## Apple Small Business Program<a class="h-anchor" href="#apple-small-business-program" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#apple-small-business-program}
Apple keeps 15% instead of 30% while your app is in the [App Store Small Business Program](https://developer.apple.com/app-store/small-business-program/). Tell FullRevenue the dates, and proceeds use 15% for every purchase and renewal made inside them.

- **In the dashboard:** open the app, then **More settings → Apple Small Business Program**. Turn on **Enrolled**, set the entry date and, if you left, the exit date. **Add period** covers a second membership. **Use existing dates from …** copies the dates saved on another App Store app in the project.
- **With the API:**
  <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">B/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">H</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_store":{"small_business_program":{"enrolled":true,"periods":[{"entry_date":"2024-01-01","exit_date":null}]}}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><p>Dates are <code>YYYY-MM-DD</code> (UTC). The exit date is the first day back at 30%. Up to 10 periods; they must not overlap.</p> <ul> <li><strong>What changes:</strong> charts with revenue type <strong>Proceeds</strong>, metrics, exports and the REST API recompute past proceeds for the dates you enter. New webhook and integration events carry <code>commission_percentage</code> 0.15 (<code>takehome_percentage</code> 0.85). Events already sent keep their values, as in RevenueCat.</li> </ul>

## What you can do from the server afterwards<a class="h-anchor" href="#what-you-can-do-from-the-server-afterwards" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-you-can-do-from-the-server-afterwards}
- **Extend a subscription** by 1 to 90 days: `POST /v2/projects/{project_id}/subscriptions/{subscription_id}/actions/extend` with `extend_by_days` and `extend_reason_code`.
- **Extend every active subscriber of a product**, for example after an outage: `POST /v2/projects/{project_id}/apps/{app_id}/actions/mass_extend`.
- **Refunds** are Apple's decision; customers ask Apple. FullRevenue records Apple's `REFUND` notification as a `CANCELLATION` with a negative price.
- **Restore a purchase from its order id**, for a customer who sends you Apple's receipt email: `POST /v2/projects/{project_id}/customers/{customer_id}/actions/restore_purchase_by_order_id` with `{"order_id":"MK5TTTVWJH"}`. FullRevenue looks the order up with Apple (needs the In-App Purchase key) and gives the customer its subscriptions and purchases, under the project's transfer behaviour.
- **Create a product in App Store Connect** from your catalog: `POST /v2/projects/{project_id}/products/{product_id}/create_in_store`. A subscription needs `{"store_information":{"duration":"ONE_MONTH","subscription_group_name":"Pro"}}`; the group is reused by name or created. Other product types need no body. Add prices, a review screenshot and localizations in App Store Connect before you submit. Needs the App Store Connect API key above.
- **Win-back offers** work with no server setup beyond the In-App Purchase key and notifications. See [Win-back offers](/docs/guides/win-back-offers).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [iOS SDK guide](/docs/sdks/ios)
- [Test with sandbox accounts and Xcode](/docs/guides/sandbox-testing)
- [Webhooks](/docs/guides/webhooks)
- [REST API v2: apps](/docs/api/rest-v2)
