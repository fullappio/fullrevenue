+++
title = "What are projects, apps and API keys? | FullRevenue Docs"
description = "A project is one product you sell. An app is that product on one store, with its own public SDK key. Secret keys belong to a project and unlock the REST API."
template = "doc-page.html"
sort_by = "none"

[extra]
section = "concepts"
slug = "projects-and-apps"
path = "/docs/concepts/projects-and-apps"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What are projects, apps and API keys? {#what-are-projects-apps-and-api-keys}

A **project** is one product you sell, such as "Scanner". It owns the catalog, the customers, the webhooks and the secret keys. An **app** is that product on one store. Each app has its own public key, which the SDK sends with every request.

## Projects<a class="h-anchor" href="#projects" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#projects}
- Signing up in the dashboard (`/signup`) or with `POST /auth/signup` creates your account and its first project.
- More projects: dashboard → **New project**, or `POST /v2/projects` while signed in to the dashboard. A secret key belongs to one project, so it cannot create projects.
- Project settings (`GET` or `POST /v2/projects/{project_id}`): `name`, `transfer_behavior` and `sandbox_transfer_behavior`. See [Customers and app user IDs](/docs/concepts/customers-and-app-user-ids#who-owns-a-restored-purchase).
- Deleting a project deletes everything in it. Only an admin can do it, and only from the dashboard.

## Apps<a class="h-anchor" href="#apps" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#apps}
Create an app per store with `POST /v2/projects/{project_id}/apps` or on the dashboard's **Apps** page.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th><code>type</code></th>
<th>Store</th>
<th>Public key prefix</th>
<th>Store id field</th>
<th>Receipts accepted today</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>app_store</code></td>
<td>Apple App Store (iOS, iPadOS, tvOS, visionOS, watchOS)</td>
<td><code>appl_</code></td>
<td><code>app_store.bundle_id</code></td>
<td>Yes</td>
</tr>
<tr>
<td><code>mac_app_store</code></td>
<td>Mac App Store</td>
<td><code>mac_</code></td>
<td><code>mac_app_store.bundle_id</code></td>
<td>Yes</td>
</tr>
<tr>
<td><code>play_store</code></td>
<td>Google Play</td>
<td><code>goog_</code></td>
<td><code>play_store.package_name</code></td>
<td>Yes</td>
</tr>
<tr>
<td><code>test_store</code></td>
<td>FullRevenue Test Store</td>
<td><code>test_</code></td>
<td>none</td>
<td>Yes</td>
</tr>
<tr>
<td><code>amazon</code></td>
<td>Amazon Appstore</td>
<td><code>amzn_</code></td>
<td><code>amazon.package_name</code></td>
<td>Yes (<a href="/docs/guides/amazon-appstore">guide</a>)</td>
</tr>
<tr>
<td><code>stripe</code></td>
<td>Stripe, your own account</td>
<td><code>strp_</code></td>
<td>none</td>
<td>Yes: posted by your backend (<a href="/docs/guides/stripe">guide</a>), or sold on FullRevenue's hosted checkout (<a href="/docs/guides/web-billing">web billing</a>)</td>
</tr>
<tr>
<td><code>paddle</code></td>
<td>Paddle Billing, your own account</td>
<td><code>pdl_</code></td>
<td>none</td>
<td>Yes: posted by your backend (<a href="/docs/guides/paddle">guide</a>)</td>
</tr>
<tr>
<td><code>roku</code></td>
<td>Roku Pay</td>
<td><code>roku_</code></td>
<td>none (<code>roku.roku_channel_id</code> tells channels apart)</td>
<td>Yes (<a href="/docs/guides/roku">guide</a>)</td>
</tr>
<tr>
<td><code>galaxy</code></td>
<td>Samsung Galaxy Store (a FullRevenue extension of the v2 API)</td>
<td><code>galx_</code></td>
<td><code>galaxy.package_name</code></td>
<td>Yes (<a href="/docs/guides/galaxy-store">guide</a>)</td>
</tr>
<tr>
<td><code>rc_billing</code></td>
<td>RevenueCat Billing</td>
<td><code>rcb_</code></td>
<td>none</td>
<td>No. Sell on the web with a <code>stripe</code> app instead</td>
</tr>
</tbody>
</table></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> http://localhost:8787/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Scanner (iOS)","type":"app_store","app_store":{"bundle_id":"com.example.scanner"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">app</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">appk6jbcorn</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Scanner (iOS)</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790798214712</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">app_store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">project_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">projujvzn2wl</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">custom_url_scheme</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">rc-3c3d62a884</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">bundle_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">com.example.scanner</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_store_connect_api_key_configured</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">false</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">subscription_key_configured</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">false</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_store_connect_vendor_number</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">}}</span></span></code></pre></div>

Store credentials, such as Apple's in-app purchase key and Google's service account, belong to the app. They are never returned by the API; responses only say whether each is configured. Setup is in [Connect the App Store](/docs/guides/app-store) and [Connect Google Play](/docs/guides/google-play).

## Which key goes where<a class="h-anchor" href="#which-key-goes-where" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-key-goes-where}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Key</th>
<th>Looks like</th>
<th>Where it lives</th>
<th>What it can do</th>
</tr>
</thead>
<tbody>
<tr>
<td>Public app key</td>
<td><code>appl_…</code>, <code>goog_…</code>, <code>test_…</code></td>
<td>In your app, passed to <code>Purchases.configure</code></td>
<td>The <a href="/docs/api/sdk-endpoints">SDK endpoints</a> for that app's project: customer info, offerings, receipts, logIn, attributes</td>
</tr>
<tr>
<td>Secret key</td>
<td><code>sk_…</code></td>
<td>Your backend and scripts only</td>
<td><a href="/docs/api/rest-v1">REST API v1</a> and <a href="/docs/api/rest-v2">v2</a> for one project, limited by its permissions</td>
</tr>
<tr>
<td>Dashboard session</td>
<td>cookie <code>fr_session</code></td>
<td>Your browser</td>
<td>The dashboard, and <code>/v2</code> for every project you are a member of</td>
</tr>
<tr>
<td>Webhook signing secret</td>
<td><code>whsec_…</code></td>
<td>Your backend</td>
<td>Verifying webhook signatures</td>
</tr>
</tbody>
</table></div>

Get an app's public key with `GET /v2/projects/{project_id}/apps/{app_id}/public_api_keys` or on the app's dashboard page. Create secret keys on **API keys** or with `POST /v2/projects/{project_id}/api_keys`. The key is returned once. See [Authentication](/docs/api/authentication).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Products and entitlements](/docs/concepts/products-and-entitlements)
- [REST API v2: apps](/docs/api/rest-v2#apps)
