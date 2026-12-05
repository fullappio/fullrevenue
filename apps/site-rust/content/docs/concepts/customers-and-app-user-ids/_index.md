+++
title = "How do customers, app user IDs and logIn work? | FullRevenue Docs"
description = "A customer is one person with one or more app user IDs. The SDK starts with an anonymous ID; logIn attaches your own ID; the project's transfer behaviour decides who\u2026"
template = "doc-page.html"
sort_by = "none"

[extra]
section = "concepts"
slug = "customers-and-app-user-ids"
path = "/docs/concepts/customers-and-app-user-ids"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do customers, app user IDs and logIn work? {#how-do-customers-app-user-ids-and-login-work}

A **customer** is one person. They can have several **app user IDs**: the anonymous ID the SDK made on first launch and the ID you pass to `logIn`. Purchases belong to the customer, so they follow the person across IDs. When a purchase that already belongs to someone else is restored, the project's **transfer behaviour** decides who gets it.

## Anonymous app user IDs<a class="h-anchor" href="#anonymous-app-user-ids" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#anonymous-app-user-ids}
Without an ID, the SDK generates one like `$RCAnonymousID:4f2c9a...` and stores it on the device. FullRevenue creates the customer the first time the SDK asks for customer info (`GET /v1/subscribers/{id}` answers 201 for a new customer).

- Anonymous IDs are fine for apps without accounts. Restores then move purchases to the device's current anonymous ID.
- An anonymous ID is lost when the app is deleted, so give users an account if they buy on several devices.

## logIn: attach your own ID<a class="h-anchor" href="#login-attach-your-own-id" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#login-attach-your-own-id}
`Purchases.logIn("user_42")` calls `POST /v1/subscribers/identify` with the current and the new ID. What happens depends on who already exists (`apps/server/src/repo/customers.ts`):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Current ID</th>
<th><code>user_42</code> already exists?</th>
<th>Result</th>
<th>Status</th>
</tr>
</thead>
<tbody>
<tr>
<td>Anonymous, with no other IDs</td>
<td>No</td>
<td>The anonymous customer takes <code>user_42</code> as a second ID and keeps its purchases</td>
<td>201</td>
</tr>
<tr>
<td>Anonymous, with no other IDs</td>
<td>Yes</td>
<td>The anonymous customer is merged into <code>user_42</code>, unless <code>user_42</code> already has an anonymous ID of its own</td>
<td>200</td>
</tr>
<tr>
<td>A known ID (not anonymous)</td>
<td>No</td>
<td>A new, empty customer <code>user_42</code></td>
<td>201</td>
</tr>
<tr>
<td>A known ID</td>
<td>Yes</td>
<td>Switches to <code>user_42</code>; nothing is merged</td>
<td>200</td>
</tr>
</tbody>
</table></div>

`logOut` makes the SDK generate a new anonymous ID. `GET /v2/projects/{project_id}/customers/{customer_id}/aliases` lists every ID of a customer, and any of them works as `customer_id` in REST API v2.

## Who owns a restored purchase<a class="h-anchor" href="#who-owns-a-restored-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-owns-a-restored-purchase}
A store purchase has one owner. When a different customer posts the same receipt (a restore or `syncPurchases()` on a second account, or after reinstalling), FullRevenue applies these rules in order (`apps/server/src/services/purchases.ts`):

1. **The owner is anonymous only:** the old anonymous customer is merged into the one posting the receipt. No setting changes this.
2. **The poster is anonymous only and the owner has a real ID:** the poster's anonymous ID is merged into the owner, like logging in as them.
3. **Otherwise** the project's `transfer_behavior` decides:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th><code>transfer_behavior</code></th>
<th>What happens</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>transfer</code> (default)</td>
<td>The purchase moves to the customer who restored it</td>
<td><code>TRANSFER</code></td>
</tr>
<tr>
<td><code>transfer_if_no_active</code></td>
<td>It moves only if the current owner has no active subscription; otherwise the receipt post fails with 7102 "receipt already in use"</td>
<td><code>TRANSFER</code> when it moves</td>
</tr>
<tr>
<td><code>keep</code></td>
<td>It stays with the first owner; the receipt post fails with 7102</td>
<td>none</td>
</tr>
<tr>
<td><code>share</code></td>
<td>The two customers are merged, so both IDs have access</td>
<td>none</td>
</tr>
</tbody>
</table></div>

Set it in the dashboard (**Project settings**) or with the API. `sandbox_transfer_behavior` overrides it for sandbox purchases; `null` uses the main setting.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"transfer_behavior":"transfer_if_no_active","sandbox_transfer_behavior":"transfer"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

Store notifications never move a purchase: only a receipt posted from a device does. A `TRANSFER` webhook carries `transferred_from` and `transferred_to`, the ID lists of both customers.

## Attributes<a class="h-anchor" href="#attributes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#attributes}
Customers carry key-value **attributes**. The SDK sets them with `setEmail`, `setDisplayName`, `setAttributes` and similar calls (`POST /v1/subscribers/{app_user_id}/attributes`). Keys that start with `$` are reserved names such as `$email`; FullRevenue refuses an invalid `$email` with code 7263 and saves the others. Attributes appear in webhooks as `subscriber_attributes` and in REST API v2 under `/attributes`. A null value deletes an attribute.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [How do I restore purchases?](/docs/help/restore-purchases)
- [Subscriptions and events](/docs/concepts/subscriptions-and-events)
- [SDK endpoints: identity](/docs/api/sdk-endpoints)
