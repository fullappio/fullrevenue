+++
title = "How does FullRevenue Cloud billing work? | FullRevenue Docs"
description = "FullRevenue Cloud has two plans. 5% of revenue above $10,000, never more than $999 a month. Enterprise has custom pricing from $50,000 a year."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "cloud-billing"
path = "/docs/guides/cloud-billing"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How does FullRevenue Cloud billing work? {#how-does-fullrevenue-cloud-billing-work}

**Building and testing are free, no card needed. Going live needs Pro, which costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month.** Enterprise has custom pricing from $50,000 a year. After your first live sale you have 14 days to start Pro; after that, live charts, customer data, exports and webhooks pause until you do. Your app keeps working the whole time: purchases are always verified and every purchase unlocks.

For a quick look at the whole product, watch the [2:32 platform demo](https://up.vocostar.com/watch/fullrevenue-platform-demo). Prices are also on [up.vocostar.com/pricing](https://up.vocostar.com/pricing).

## The two plans<a class="h-anchor" href="#the-two-plans" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-two-plans}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Plan</th>
<th>Price</th>
<th>Who it is for</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Pro</strong></td>
<td>$0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. The rate never rises</td>
<td>Every app on FullRevenue Cloud, up to $1,000,000 of tracked revenue a month. <a href="https://up.vocostar.com/signup">Start for free</a></td>
</tr>
<tr>
<td><strong>Enterprise</strong></td>
<td>Custom pricing from $50,000 a year</td>
<td>Apps above $1,000,000 a month, or teams that need SCIM, long audit retention, compliance exports, the SLA or a commercial licence. <a href="https://up.vocostar.com/contact-sales">Contact sales</a></td>
</tr>
</tbody>
</table></div>

What each plan includes:

- **Pro** includes every feature (paywalls, experiments, charts, integrations and webhooks), unlimited apps, projects and teammates, organizations, custom roles and single sign-on (SAML 2.0 and OpenID Connect, verified domains, required SSO). Audit logs keep 90 days. Email support sends a first reply within 2 business days; this is a target, not an SLA.
- **Enterprise** includes everything in Pro with volume pricing, plus SCIM, audit retention from 30 days to 10 years (or forever), signed compliance exports, data location settings (Cloud runs in the US only today), a 99.9% uptime [SLA](/docs/guides/sla), 1-hour support when purchases fail, and a commercial licence to self-host with every `ee/` feature. FullRevenue marks your account as Enterprise when the contract is signed.

An account with no plan is in the build stage. It is not a plan you pick: every new account starts there, and it ends when you start Pro. With no plan you get every product feature for building and testing, but no organizations, custom roles or single sign-on. [Which plan has which feature](/docs/guides/enterprise) has the full table.

### What a month of Pro costs<a class="h-anchor" href="#what-a-month-of-pro-costs" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-a-month-of-pro-costs}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Tracked revenue in the month</th>
<th>Pro bill</th>
</tr>
</thead>
<tbody>
<tr>
<td>$9,000</td>
<td>$0</td>
</tr>
<tr>
<td>$10,001</td>
<td>$0.01</td>
</tr>
<tr>
<td>$50,000</td>
<td>$200</td>
</tr>
<tr>
<td>$209,800 or more</td>
<td>$999 (the cap)</td>
</tr>
</tbody>
</table></div>

## What counts as tracked revenue<a class="h-anchor" href="#what-counts-as-tracked-revenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-counts-as-tracked-revenue}

Tracked revenue is the sum, in US dollars at the exchange rate of the purchase date, of the production purchases that earned money in every project you own, in one calendar month (UTC).

- **Counted:** new purchases, renewals and one-time purchases, from every store, in the month they were made.
- **Not counted:** sandbox and Test Store purchases, free trials, refunds, history written by a [RevenueCat import](/docs/migrate/importer), and history copied in by a [move](/docs/guides/move-projects) from another server (that revenue was tracked there).
- **Refunds are not subtracted.** A refunded purchase still counts in the month it was made.

The Billing page updates the numbers about once an hour.

## Start Pro<a class="h-anchor" href="#start-pro" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#start-pro}

1. Open your account menu → **Billing** (`/account/billing`).
2. Click **Start Pro**. Stripe Checkout opens and asks for a card. You pay $0 today.
3. Billing starts on the 1st of next month and repeats on the 1st of every month, with no proration. Each invoice charges the bill for the month before. Under $10,000 of tracked revenue that bill is $0.

FullRevenue bills through its own Stripe account. It never touches the Stripe account you sell with. In Stripe, the subscription is called **FullRevenue Pro**.

The Billing page shows:

- your stage (building, grace with its end date, paused, Pro or Enterprise) and the **Start Pro** button;
- **tracked revenue** this month, in total and per project, and the **bill so far**;
- the two plans, with **Start Pro**, **Manage billing** or **Contact sales**, and what each plan includes;
- **invoices**, with links to Stripe's invoice page and PDF.

An account has one Pro subscription. While it is active, **Start Pro** is not offered again, and a second Checkout opened in another tab is closed automatically.

## The go-live gate<a class="h-anchor" href="#the-go-live-gate" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-go-live-gate}

**Going live** means your account's first live sale: a production purchase that earned money, in any project you own. Sandbox, Test Store, trial, imported and moved-in purchases do not count. From that sale you have 14 days to start Pro.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Stage</th>
<th>When</th>
<th>What happens</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Building</strong></td>
<td>No live sale yet, no plan</td>
<td>Everything works. The setup checklist ends with "Start Pro before you release"</td>
</tr>
<tr>
<td><strong>Grace</strong></td>
<td>A live sale, no plan, within the 14 days</td>
<td>Everything works. A banner on every page shows the end date, and you get an email at once and a reminder 2 days before the end</td>
</tr>
<tr>
<td><strong>Paused</strong></td>
<td>A live sale, no plan, after the 14 days</td>
<td>Live data and outbound deliveries pause (below). A red banner shows on every page, and you get one email</td>
</tr>
<tr>
<td><strong>Active</strong></td>
<td>Pro (active or past due) or Enterprise</td>
<td>Everything works. Held deliveries are sent</td>
</tr>
</tbody>
</table></div>

The project's owner pays. Every project follows its owner's stage, including projects in an organization.

### What pauses<a class="h-anchor" href="#what-pauses" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-pauses}

When the owner's account is paused:

- **Reads of live data answer 402 `plan_required`**, in the dashboard and the API: overview metrics, charts, attribution, benchmarks, customer lists, the customer list and customer pages in the dashboard, transactions, ad revenue, payment recovery cases, win-back campaigns and FullRevenue AI conversations and insights. Sandbox reads (`environment=sandbox`) of the overview, charts, transactions, attribution and one customer keep working.
- **Creating or editing paywalls, experiments, targeting rules and customer lists answers 402.** Paywalls and experiments that are already live keep serving.
- **Webhook and integration deliveries of production events are held**, not dropped (below). Test events from "Send test" are still sent.
- **Scheduled data exports wait** and run from where they stopped once Pro starts.

### What never pauses<a class="h-anchor" href="#what-never-pauses" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-never-pauses}

In every stage, these keep working:

- the SDK and every SDK endpoint;
- receipt and purchase verification, so every purchase unlocks;
- entitlements and customer info;
- App Store and Google Play server notifications;
- the REST v1 subscriber endpoints, and REST v2 reads of one customer, subscription or purchase with a secret key, so your backend can still check access;
- sandbox and Test Store data everywhere;
- sign-up, projects, apps, store credentials, products, entitlements and offerings;
- paywalls and experiments that are already running;
- settings: payment recovery on and off, pausing or deleting a win-back campaign, benchmark sharing and the ads setup;
- imports, moves and a move's full export (your data can always leave), members and API keys.

### The 402 plan_required error<a class="h-anchor" href="#the-402-plan_required-error" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-402-plan_required-error}

A paused read answers HTTP 402 with this body:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">error</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">plan_required</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">message</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Live data is paused because this account has no plan. Start Pro on the Billing page: it costs $0 until your apps make $10,000 a month.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">doc_url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/docs/api/errors#plan-required</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">retryable</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">upgrade_url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/account/billing</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

A teammate who is not the owner gets a message that names the owner: "Live data is paused because the project owner, Dana, has not started Pro. Ask them to start it on their Billing page." In the dashboard, the page shows a panel with **Start Pro** for the owner. See [API errors](/docs/api/errors#plan-required).

### Held webhooks and integration deliveries<a class="h-anchor" href="#held-webhooks-and-integration-deliveries" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#held-webhooks-and-integration-deliveries}

While the owner's account is paused, deliveries of production events to [webhooks](/docs/guides/webhooks) and [integrations](/docs/guides/integrations) are held:

- The delivery log shows them as **Held: start Pro to send**, and the API returns `status: "held"`.
- When Pro starts, held deliveries go out in order, oldest first.
- A delivery held for more than 30 days is marked failed instead of sent.
- Sandbox and Test Store events are never held.

## Payment failures<a class="h-anchor" href="#payment-failures" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#payment-failures}

Stripe is the source of truth for your subscription.

- **Past due.** A payment failed and Stripe is retrying it. You keep Pro and everything works. A banner on every page links to your card, and you get one email per invoice.
- **Unpaid.** Every retry failed. The account goes back to no plan. A live account is paused at once, because its 14 days were already used.
- **Canceled.** The plan ended. The account goes back to no plan, and a live account is paused at once.

To end a pause, start Pro again from the Billing page. An unpaid invoice stays open and payable there.

## Change your card or cancel<a class="h-anchor" href="#change-your-card-or-cancel" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#change-your-card-or-cancel}

**Manage billing** opens Stripe's Customer Portal. There you change the card, see invoices or cancel. A cancelled Pro plan stays active until the end of the period. After that, the account has no plan, and a live account is paused.

## Emails and banners<a class="h-anchor" href="#emails-and-banners" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#emails-and-banners}

- **No plan, after the first live sale:** at most three emails. One when the first live sale is seen, a reminder 2 days before the 14 days end, and one when the account is paused. A banner on every page in grace and when paused.
- **Pro:** an email when the month's bill reaches the $999 cap ("you will not pay more this month"), and at 80% and 100% of $1,000,000, when Enterprise fits better.
- **A failed payment:** a banner on every page with a link to update your card, and one email per invoice.

## Enterprise<a class="h-anchor" href="#enterprise" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#enterprise}

Enterprise is a contract with custom pricing from $50,000 a year. [Contact sales](https://up.vocostar.com/contact-sales) or open [a GitHub issue](https://github.com/fullappio/fullrevenue/issues). Enterprise accounts are never paused, and the Billing page shows the bill as "By contract".

## Billing on a server you run yourself<a class="h-anchor" href="#billing-on-a-server-you-run-yourself" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#billing-on-a-server-you-run-yourself}

Self-hosted servers have no billing and no go-live gate. The Billing page says billing is only on FullRevenue Cloud, and `/v2/billing` answers 404. There is no metering. The `ee/` features (organizations, custom roles, single sign-on and the rest) need an Enterprise licence key on a self-hosted server. See [Self-hosting](/docs/guides/self-hosting), and [Move between self-host and Cloud](/docs/guides/move-projects) to switch either way.

## API<a class="h-anchor" href="#api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#api}

These endpoints take a dashboard session, not an API key. See the [API reference](/docs/api/extensions#cloud-billing).

- `GET /v2/billing` returns `account.plan` (`none`, `pro` or `enterprise`) and its Stripe `status`, `gate` (`stage`: `building`, `grace`, `paused` or `active`, with `live_at`, `grace_ends_at` and `grace_days`), the plans, this month's `usage` (`tracked_revenue_usd`, per project, `bill_usd`, `pro_bill_usd`, `free_up_to_usd`, `cap_usd`), `flags` for banners (`past_due`, `unpaid`, `live_grace`, `live_paused`, `over_pro_limit`) and the invoices.
- `POST /v2/billing/checkout` with `{ "plan": "pro" }` returns the Stripe Checkout URL.
- `POST /v2/billing/portal` returns the Customer Portal URL.
- `GET /auth/me` returns `account.gate` and `account.project_gates`, the stage of each project's owner.
