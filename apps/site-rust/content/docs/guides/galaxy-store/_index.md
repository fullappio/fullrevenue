+++
title = "How do I connect the Samsung Galaxy Store to FullRevenue? | FullRevenue"
description = "Create a Galaxy Store app with your package name and a Seller Portal service account, build your Android app with the RevenueCat SDK's Galaxy module pointed at\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "galaxy-store"
path = "/docs/guides/galaxy-store"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I connect the Samsung Galaxy Store to FullRevenue? {#how-do-i-connect-the-samsung-galaxy-store-to-fullrevenue}

Three steps: create a Galaxy Store app with your **package name** and a Seller Portal **service account**, build the app with the RevenueCat SDK's Galaxy module pointed at FullRevenue, and set FullRevenue's URL for Samsung's **server notifications**. Purchases from the Galaxy Store unlock the same entitlements as Google Play. Setup mirrors [RevenueCat's Galaxy Store guide](https://www.revenuecat.com/docs/platform-resources/galaxy-platform-resources/galaxy-setup-guide).

## 1. Create the app and the service account<a class="h-anchor" href="#1-create-the-app-and-the-service-account" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-create-the-app-and-the-service-account}
1. In [Samsung Seller Portal](https://seller.samsungapps.com), open **Assistance → API Service → Create Service Account**, select the **Publishing & Item** and **GSS** scopes, and click **Download Key**. Samsung shows the key only once.
2. In the dashboard, **Apps → Add app → Galaxy Store**, enter the package name, then paste the service account ID, drop the key file and click **Check credentials**.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner Galaxy","type":"galaxy","galaxy":{"package_name":"com.example.scanner","galaxy_service_account_id":"&#x3C;id>","galaxy_service_account_private_key":"-----BEGIN PRIVATE KEY-----\n…"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

- `galaxy` is a FullRevenue extension of the v2 API: RevenueCat's v2 API has no Galaxy app object. The app's public key starts with `galx_`, the prefix the SDK requires.
- The private key is sealed and never returned. FullRevenue signs a JWT with it for Samsung's access tokens; the check then reads a made-up subscription, so a wrong account or a missing scope shows up here.
- Create products with `store_identifier` set to each item ID: subscriptions, consumables and non-consumables. **Import products** lists your in-app items; Samsung's API does not list subscriptions, so add those with **New product**.

## 2. Build the app with the Galaxy module<a class="h-anchor" href="#2-build-the-app-with-the-galaxy-module" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-build-the-app-with-the-galaxy-module}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// build.gradle: implementation("com.revenuecat.purchases:purchases-store-galaxy:&#x3C;version>")</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"https://up.vocostar.com"</span><span style="color:var(--code-fg)">)   </span><span style="color:var(--code-comment);font-style:italic">// or your own server, before configure</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-fg)">(GalaxyConfiguration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-keyword)">this</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-string)">"galx_…"</span><span style="color:var(--code-fg)">).</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">())</span></span></code></pre></div>

React Native: add `react-native-purchases-store-galaxy` and configure with `store: "GALAXY"`.

The SDK posts each purchase to `POST /v1/receipts` with Samsung's purchase ID as `fetch_token`. FullRevenue reads the receipt from Samsung (no credentials needed), and a subscription's state with the service account. Answers:
- `purchased_products.<item>.should_consume` is true for products the catalog marks consumable, so the SDK consumes them; everything else is acknowledged.
- An unknown purchase or another app's purchase answers **400**. Samsung being down, or a subscription without a service account, answers **5xx**: the SDK leaves the purchase unfinished and tries again.
- Purchases made in IAP test mode by license testers are **sandbox**.

## 3. Server notifications<a class="h-anchor" href="#3-server-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-server-notifications}
1. Copy the app's URL, `https://<your server>/v1/notifications/galaxy/{app_id}`, from the app page and set it in Seller Portal for the app's in-app purchases.
2. Send Samsung's test notification; the app page turns green.
3. Optional but recommended: paste the seller's **IAP public key** (Assistance → API Service → IAP Key). Every notification's signature is then checked. Without it, FullRevenue trusts nothing in a notification and reads the purchase from Samsung instead, which is also how RevenueCat works.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Samsung</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>ARS_SUBSCRIBED</code>, a new purchase</td>
<td>INITIAL_PURCHASE (TRIAL or INTRO for free and tiered first periods)</td>
</tr>
<tr>
<td><code>ARS_RENEWED</code>, <code>ARS_OUT_GRACE_PERIOD</code></td>
<td>RENEWAL</td>
</tr>
<tr>
<td><code>ARS_UNSUBSCRIBED</code>, <code>ARS_RESUBSCRIBED</code></td>
<td>CANCELLATION, UNCANCELLATION</td>
</tr>
<tr>
<td><code>ARS_IN_GRACE_PERIOD</code></td>
<td>BILLING_ISSUE; access continues to the grace end</td>
</tr>
<tr>
<td>The end date passes</td>
<td>EXPIRATION</td>
</tr>
<tr>
<td><code>ARS_UPDOWNGRADED</code></td>
<td>PRODUCT_CHANGE on the old subscription; the new plan is its own subscription for the same customer</td>
</tr>
<tr>
<td><code>ARS_REFUNDED</code>, <code>ITEM_REFUNDED</code></td>
<td>CANCELLATION (CUSTOMER_SUPPORT), access ends</td>
</tr>
<tr>
<td><code>ARS_PRICECHANGE_AGREED</code></td>
<td>PRICE_INCREASE_CONSENT_APPROVED</td>
</tr>
</tbody>
</table></div>

Refunds and cancellations also work from the API, through Samsung: `POST /v2/projects/{project_id}/subscriptions/{id}/transactions/{transaction_id}/actions/refund` (RevenueCat's "refund a Play Store or Galaxy subscription's transaction") and `…/subscriptions/{id}/actions/cancel`. Webhooks report `store: GALAXY`; take-home estimates use Samsung's standard 30% share.
