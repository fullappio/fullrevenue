+++
title = "How do I restore purchases? | FullRevenue Docs"
description = "Call restorePurchases from a Restore button, or syncPurchases silently. The project's transfer behaviour decides who owns a purchase another user already has."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "restore-purchases"
path = "/docs/help/restore-purchases"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I restore purchases? {#how-do-i-restore-purchases}

Call the SDK's `restorePurchases()` from a **Restore purchases** button, the same code you use with RevenueCat. The SDK posts the device's store receipts to `POST /v1/receipts`, and FullRevenue answers with the updated customer info. If the purchase already belongs to another user, the project's **transfer behaviour** decides what happens: by default the purchase moves to the user who restored it, and FullRevenue sends a `TRANSFER` webhook.

## Restore or sync<a class="h-anchor" href="#restore-or-sync" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#restore-or-sync}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Call</th>
<th>When to use it</th>
<th>What the user sees</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>restorePurchases()</code></td>
<td>The user taps <strong>Restore purchases</strong></td>
<td>On iOS, it may ask the user to sign in to their Apple account</td>
</tr>
<tr>
<td><code>syncPurchases()</code></td>
<td>Silently, for example once after a migration, so FullRevenue learns about purchases it has not seen</td>
<td>Nothing</td>
</tr>
</tbody>
</table></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// iOS</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-punct)">()</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Android</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.sharedInstance.</span><span style="color:var(--code-function)">restorePurchasesWith</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  onError </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> { error </span><span style="color:var(--code-keyword)">-></span><span style="color:var(--code-comment);font-style:italic"> /* show error.message */</span><span style="color:var(--code-fg)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  onSuccess </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> { customerInfo </span><span style="color:var(--code-keyword)">-></span><span style="color:var(--code-comment);font-style:italic"> /* check customerInfo.entitlements */</span><span style="color:var(--code-fg)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">)</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="ts"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// React Native</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-punct)">();</span></span></code></pre></div>

RevenueCat recommends calling restore only from a button, not on every launch ([RevenueCat docs](https://www.revenuecat.com/docs/getting-started/restoring-purchases)). The same advice applies here.

## Who owns a restored purchase<a class="h-anchor" href="#who-owns-a-restored-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-owns-a-restored-purchase}
FullRevenue follows the project setting `transfer_behavior`. The four values match RevenueCat's options ([RevenueCat docs](https://www.revenuecat.com/docs/projects/restore-behavior)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th><code>transfer_behavior</code></th>
<th>When another known user already owns the purchase</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>transfer</code> (default)</td>
<td>The purchase moves to the user who restored it. FullRevenue sends a <code>TRANSFER</code> event</td>
</tr>
<tr>
<td><code>transfer_if_no_active</code></td>
<td>The purchase moves only if the current owner has no active subscription. Otherwise the restore fails with 7102</td>
</tr>
<tr>
<td><code>keep</code></td>
<td>The purchase stays with its owner. The restore fails with HTTP 400, code 7102, "The receipt is already in use by another subscriber."</td>
</tr>
<tr>
<td><code>share</code></td>
<td>The two users are merged into one customer, so both IDs share the purchase</td>
</tr>
</tbody>
</table></div>

Two cases never depend on the setting:
- If the current owner is **anonymous** (`$RCAnonymousID:...`), it is always merged into the user who restored.
- If the user restoring is **anonymous** and the owner is a known user, the anonymous ID is merged into the owner.

Change the setting on the dashboard's project settings, or with the API:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"transfer_behavior":"transfer_if_no_active","sandbox_transfer_behavior":"transfer"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

`sandbox_transfer_behavior` applies to sandbox purchases. Leave it `null` to use `transfer_behavior` for both. More background is in [Who owns a restored purchase](/docs/concepts/customers-and-app-user-ids#who-owns-a-restored-purchase).

## The TRANSFER webhook<a class="h-anchor" href="#the-transfer-webhook" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-transfer-webhook}
When a subscription moves, your webhook receives an event like this one, captured from a local run:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">api_version</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">1.0</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">event</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">90CB2D5B-DDD2-4F25-9430-4E5290CC493A</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">TRANSFER</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">TEST_STORE</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">app_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appvnrm0a5h</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">environment</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">SANDBOX</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">transferred_from</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">alice</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">transferred_to</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">bob</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">event_timestamp_ms</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1790800924235</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">subscriber_attributes</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {}</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Use it to move access in your own database from the `transferred_from` IDs to the `transferred_to` IDs.

## If the restore fails with 7102<a class="h-anchor" href="#if-the-restore-fails-with-7102" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#if-the-restore-fails-with-7102}
1. The project uses `keep`, or `transfer_if_no_active` while the owner still has an active subscription.
2. Tell the user the purchase belongs to another account, and ask them to sign in with that account.
3. If the rule is too strict for your app, switch to `transfer`.

## If the restore finds nothing<a class="h-anchor" href="#if-the-restore-finds-nothing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#if-the-restore-finds-nothing}
1. Check that the user is signed in to the same Apple or Google account that bought.
2. Check that the purchase is for this app's bundle ID or package name.
3. Check the server log for a 5xx on `/v1/receipts`. See [Why does FullRevenue answer 4xx or 5xx to a receipt?](/docs/help/receipt-errors-4xx-vs-5xx)

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Customers and app user IDs](/docs/concepts/customers-and-app-user-ids)
- [Why is my entitlement not active?](/docs/help/entitlement-not-active)
- [Webhook events](/docs/api/webhook-events)
