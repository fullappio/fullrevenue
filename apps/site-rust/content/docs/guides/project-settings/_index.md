+++
title = "Which project settings does FullRevenue have? | FullRevenue Docs"
description = "Rename the project, limit who can test with sandbox purchases, hand ownership to another admin, keep brand colours and fonts for paywalls, block abusive app user IDs,\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "project-settings"
path = "/docs/guides/project-settings"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Which project settings does FullRevenue have? {#which-project-settings-does-fullrevenue-have}

Open **Project settings** in the sidebar. The tabs are **General**, **AI features**, **Benchmarks** (FullRevenue Cloud; see [Benchmarks](/docs/guides/benchmarks)), **Brand**, **Audit logs**, **Blocked customers**, **Collaborators**, **Verified Metrics** and **Domains**. Everything on them also has an API v2 endpoint, so you can script it with a secret key. This guide covers General, Brand, Blocked customers and Verified Metrics; see [Invite your team](/docs/guides/team) for Collaborators and [Custom domains](/docs/guides/custom-domains) for Domains.

## General<a class="h-anchor" href="#general" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#general}

- **Project name** and **project ID**. The ID (`proj…`) goes in every API v2 path: `/v2/projects/{project_id}/…`.
- **Handling multiple app user IDs.** What happens when a purchase already owned by one app user ID is restored by another. See [who owns a restored purchase](/docs/concepts/customers-and-app-user-ids#who-owns-a-restored-purchase).
- **Sandbox testing access**, **Transfer project ownership** and **Delete project**, below.

### Sandbox testing access<a class="h-anchor" href="#sandbox-testing-access" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sandbox-testing-access}

"Allow testing entitlements and in-app currency for" decides who gets anything from **sandbox purchases**: App Store sandbox, Google Play test purchases, Xcode StoreKit testing and every [Test Store](/docs/guides/test-store) purchase.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Setting</th>
<th>What happens</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Anybody</strong> (default)</td>
<td>Every sandbox purchase unlocks entitlements and credits in-app currency.</td>
</tr>
<tr>
<td><strong>Allowlisted app user IDs</strong></td>
<td>Only customers with one of the listed app user IDs (up to 500, any alias counts) get entitlements and currency from sandbox purchases.</td>
</tr>
<tr>
<td><strong>Nobody</strong></td>
<td>Sandbox purchases never unlock entitlements or credit currency.</td>
</tr>
</tbody>
</table></div>

The server enforces it. A sandbox purchase by someone outside the setting is still recorded and still sent to your webhooks, so you can see it, but customer info shows no entitlement for it, API v2 `active_entitlements` leaves it out (its subscription shows `gives_access: false`), and product grants credit no currency. Production purchases are never affected.

Use **Allowlisted app user IDs** when people outside your team can reach sandbox purchases, for example through a TestFlight build that anyone with the link can install.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"sandbox_testing_access":"allowlist","sandbox_testers":["qa_tester_1","qa_tester_2"]}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

### Transfer project ownership<a class="h-anchor" href="#transfer-project-ownership" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#transfer-project-ownership}

Every project has one **owner**: the person who created it, or the person it was handed to. Only the owner can transfer the project, and only to a collaborator who already has the **Admin** role. Click **Transfer ownership**, pick the admin and type the project name. You stay an admin. You both get an email, and the audit log records it. The owner always stays an Admin member: nobody can remove or demote them, and they transfer the project before they leave. If the owner's account is deleted, any admin can transfer the project.

### Delete project<a class="h-anchor" href="#delete-project" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#delete-project}

Admins can delete a project from the dashboard after typing its name. Its apps, SDK keys, catalog, customers, purchase history, webhooks and API keys are deleted at once, and apps using its keys stop working. This cannot be undone.

## Brand<a class="h-anchor" href="#brand" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#brand}

Keep your app's colours, gradients and fonts in one place for paywalls.

- **Colour presets:** a name, a light colour and an optional dark-mode colour (`#RRGGBB` or `#RRGGBBAA`), up to 50.
- **Gradient presets:** linear (with an angle) or radial, 2 to 10 stops, up to 50.
- **Fonts:** TrueType or OpenType files up to 5 MB. Each weight and style is its own file.

The [paywall editor](/docs/guides/paywalls) shows colour presets under every colour field and gradient presets in background pickers; one click applies the colour. Its font picker lists your uploaded fonts. Apps also receive every preset as a named colour in the offerings response (`ui_config.app.colors`), keyed by the preset's key, so a paywall written in JSON can use `{"type": "alias", "value": "brand_gold"}`. The editor copies a preset's value into the paywall, so deleting a preset later does not change paywalls built in the editor.

API: `GET` and `POST /v2/projects/{project_id}/brand`, and `/v2/projects/{project_id}/fonts`.

## Blocked customers<a class="h-anchor" href="#blocked-customers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#blocked-customers}

Block an app user ID when someone abuses refunds, shares one account widely or uses forged receipts. A blocked customer **loses access to paid features on every platform at once**:

- Customer info has no entitlements, in the SDK, through a subscriber access token and in REST API v1.
- API v2 `active_entitlements` is empty, their subscriptions show `gives_access: false`, and targeting and audiences see no entitlements.
- New purchases credit no in-app currency.
- Their purchases cannot be restored onto another app user ID: a restore on a fresh ID answers `7102` (receipt already in use) whatever the project's transfer behaviour, so a new account does not bring the access back.

What stays the same: their purchases are still recorded, revenue still counts, and **webhooks are still sent** with their usual `entitlement_ids`. If your backend grants access from webhooks, check the block list there:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-string)"> https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/blocked_customers/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_USER_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-comment);font-style:italic">   # 200 when blocked, 404 when not</span></span></code></pre></div>

A customer is blocked when any of its app user IDs is blocked, and you can block an ID before it is ever seen. **Unblock** gives access back immediately. Each block and unblock is in the audit log.

## Verified Metrics<a class="h-anchor" href="#verified-metrics" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#verified-metrics}

Publish a public page with your production numbers, computed by FullRevenue, for investors, buyers or a public "open startup" post. The page lives on the API host: `https://up.vocostar.com/verified/<slug>` on FullRevenue Cloud, `https://<your server>/verified/<slug>` when you host it yourself.

1. Open **Project settings → Verified Metrics**.
2. Pick a **share URL** slug (3 to 40 characters: a-z, 0-9 and dashes; the dashboard checks it is free) and a **display name**.
3. Pick a **chart type**: **Number & sparklines** (each number with its last 28 days), **Only numbers**, or **Line charts** (a larger chart of the last 12 calendar months, one point per month).
4. Order the six metrics (MRR, Revenue, Active subscriptions, Active trials, New customers, Active customers) and hide the ones you do not want to show.
5. Optionally show an uploaded image as the project icon, and links to your App Store and Google Play pages.
6. Click **Publish**. **Unpublish** takes the page down at once; publishing again keeps the same URL.

What the page shows, and does not:

- **Totals only:** each visible metric's current value with its sparkline or monthly chart, from production purchases. In Line charts, MRR, active subscriptions and active trials are the value at each month's end (the current month live), revenue and new customers are monthly totals, and active customers shows its value only. No customers, app user IDs, sandbox purchases or project ID.
- **Fresh within 15 minutes.** The page is cached (5 minutes in browsers, 15 at the edge). Saving or unpublishing clears the cache on FullRevenue Cloud.
- **Link previews:** `/verified/<slug>/og.png` is a 1200×630 image with the name and up to three metrics. `/verified/<slug>/metrics.json` has the same numbers as JSON.

### Use your own domain<a class="h-anchor" href="#use-your-own-domain" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-your-own-domain}

Serve the page at the root of a subdomain you own, such as `https://metrics.yourapp.com`.

1. Under **Custom domain**, enter the domain and click **Save domain**.
2. Add the two DNS records shown: a CNAME from your domain to the target, and a TXT record `_fullrevenue.<your domain>` that proves you own it.
3. Click **Verify**. DNS changes can take a few minutes to show.

Once verified and published, the domain serves the page at `/`, its numbers at `/metrics.json` and its preview at `/og.png`, and nothing else. On FullRevenue Cloud the domain also needs a TLS certificate, which FullRevenue adds after verification; the tab shows its state. When you host FullRevenue yourself, serve the domain over HTTPS with your own proxy or load balancer.

New customers and active customers count everyone your apps have seen, because customers have no environment; the money and subscription numbers are production only. Definitions match the [Overview cards and charts](/docs/guides/charts).
