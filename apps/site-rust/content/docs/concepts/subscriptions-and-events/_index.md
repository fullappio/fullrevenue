+++
title = "Subscriptions and events | FullRevenue Docs"
description = "FullRevenue keeps one record per subscription, updates it from receipts and store notifications, compares the old and new state, and records RevenueCat-style events\u2026"
template = "doc-page.html"
sort_by = "none"

[extra]
section = "concepts"
slug = "subscriptions-and-events"
path = "/docs/concepts/subscriptions-and-events"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How does FullRevenue track a subscription's lifecycle and which events does it send? {#how-does-fullrevenue-track-a-subscriptions-lifecycle-and-which-events-does-it-send}

FullRevenue keeps one record per subscription and updates it whenever the device posts a receipt or the store sends a notification. After each update it compares the old state with the new one, and every difference becomes an **event** with RevenueCat's name, such as `RENEWAL` or `CANCELLATION`. Events are stored, shown in the dashboard and sent to your webhooks.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span> receipt (device) ─┐                      ┌─▶ customer info (entitlements)</span></span>&#10;<span class="line"><span>                   ├─▶ subscription state ─┤</span></span>&#10;<span class="line"><span> store notification┘      old vs new       └─▶ events ─▶ webhooks, event log</span></span>&#10;<span class="line"><span>                                ▲</span></span>&#10;<span class="line"><span>            a job every 30 seconds records EXPIRATION when access runs out</span></span></code></pre></div>

## One record per subscription<a class="h-anchor" href="#one-record-per-subscription" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#one-record-per-subscription}
A subscription is keyed by the store's own id, so every renewal updates the same record:
- **App Store:** the `original_transaction_id`.
- **Google Play:** the purchase token.
- **Test Store:** the `test_<ms>_<id>` token.

The record holds the product, the current period, the expiry, the grace period end, whether auto-renew is off (`unsubscribe_detected_at`), billing problems (`billing_issues_detected_at`), refunds, pauses, family sharing and the price.

## Which change produces which event<a class="h-anchor" href="#which-change-produces-which-event" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-change-produces-which-event}
The rules live in `packages/core/src/events.ts`.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What changed</th>
<th>Event</th>
</tr>
</thead>
<tbody>
<tr>
<td>A subscription is seen for the first time (including a free trial)</td>
<td><code>INITIAL_PURCHASE</code></td>
</tr>
<tr>
<td>A new period started: a renewal, a trial converting, a lapsed customer coming back, a recovered billing problem</td>
<td><code>RENEWAL</code> (<code>is_trial_conversion: true</code> after a trial)</td>
</tr>
<tr>
<td>Auto-renew was turned off</td>
<td><code>CANCELLATION</code> with <code>cancel_reason</code> <code>UNSUBSCRIBE</code>, <code>BILLING_ERROR</code>, <code>PRICE_INCREASE</code>, <code>DEVELOPER_INITIATED</code> or <code>UNKNOWN</code></td>
</tr>
<tr>
<td>Auto-renew was turned back on</td>
<td><code>UNCANCELLATION</code></td>
</tr>
<tr>
<td>The store refunded it</td>
<td><code>CANCELLATION</code> with <code>cancel_reason: CUSTOMER_SUPPORT</code> and a negative price</td>
</tr>
<tr>
<td>A refund was reversed</td>
<td><code>REFUND_REVERSED</code></td>
</tr>
<tr>
<td>A renewal charge failed</td>
<td><code>BILLING_ISSUE</code> (with <code>grace_period_expiration_at_ms</code>)</td>
</tr>
<tr>
<td>The product changed now (upgrade), or a change is scheduled for the next renewal (downgrade, crossgrade)</td>
<td><code>PRODUCT_CHANGE</code> (with <code>new_product_id</code>)</td>
</tr>
<tr>
<td>The period got longer without a payment (App Store extension, Google Play deferral)</td>
<td><code>SUBSCRIPTION_EXTENDED</code></td>
</tr>
<tr>
<td>A Google Play pause was scheduled</td>
<td><code>SUBSCRIPTION_PAUSED</code> (with <code>auto_resume_at_ms</code>)</td>
</tr>
<tr>
<td>The store asks for, or gets, consent to a price increase</td>
<td><code>PRICE_INCREASE_CONSENT_REQUIRED</code>, <code>PRICE_INCREASE_CONSENT_APPROVED</code></td>
</tr>
<tr>
<td>Access ended (including the grace period)</td>
<td><code>EXPIRATION</code> with <code>expiration_reason</code></td>
</tr>
<tr>
<td>A one-time purchase</td>
<td><code>NON_RENEWING_PURCHASE</code></td>
</tr>
<tr>
<td>A purchase moved to another customer on restore</td>
<td><code>TRANSFER</code></td>
</tr>
</tbody>
</table></div>

`EXPIRATION` comes from a background job, not from the store: every 30 seconds (every minute on FullRevenue Cloud) the server records `EXPIRATION` for subscriptions whose access has ended and that were not refunded. The same job sends due webhooks and, once a day per Google Play app, checks Google's voided purchases for refunds.

Every event's payload is on [Webhook events](/docs/api/webhook-events).

## States in REST API v2<a class="h-anchor" href="#states-in-rest-api-v2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#states-in-rest-api-v2}
REST API v2 reports each subscription's `status`, computed from the record (`apps/server/src/routes/v2/shapes.ts`):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th><code>status</code></th>
<th>Meaning</th>
<th><code>gives_access</code></th>
</tr>
</thead>
<tbody>
<tr>
<td><code>trialing</code></td>
<td>In a free trial</td>
<td>yes</td>
</tr>
<tr>
<td><code>active</code></td>
<td>Paid and current</td>
<td>yes</td>
</tr>
<tr>
<td><code>in_grace_period</code></td>
<td>The period ended, the charge failed, and the store grants a grace period</td>
<td>yes</td>
</tr>
<tr>
<td><code>in_billing_retry</code></td>
<td>Access ended while the store still retries the charge</td>
<td>no</td>
</tr>
<tr>
<td><code>paused</code></td>
<td>A Google Play subscription is paused</td>
<td>no</td>
</tr>
<tr>
<td><code>expired</code></td>
<td>Access ended</td>
<td>no</td>
</tr>
</tbody>
</table></div>

`auto_renewal_status` is `will_renew`, `will_not_renew`, `will_change_product` or `will_pause`.

## Where changes come from<a class="h-anchor" href="#where-changes-come-from" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-changes-come-from}
- **Receipts from the device** (`POST /v1/receipts`): every purchase, restore and `syncPurchases()`. With the App Store in-app purchase key, FullRevenue asks Apple's App Store Server API for the full history and renewal state. For Google Play it reads the purchase from the Play Developer API and acknowledges it within Google's 3-day limit.
- **App Store Server Notifications v2:** `SUBSCRIBED`, `DID_RENEW`, `DID_FAIL_TO_RENEW`, `GRACE_PERIOD_EXPIRED`, `DID_CHANGE_RENEWAL_STATUS`, `DID_CHANGE_RENEWAL_PREF`, `EXPIRED`, `REFUND`, `REFUND_REVERSED`, `REVOKE`, `RENEWAL_EXTENDED`, `OFFER_REDEEMED`, `ONE_TIME_CHARGE` and `PRICE_INCREASE` update the record. Other types are stored and acknowledged. See [App Store setup](/docs/guides/app-store).
- **Google Play real-time developer notifications:** each subscription or one-time product notification makes FullRevenue read the purchase again from the Play Developer API; voided-purchase notifications record refunds. See [Google Play setup](/docs/guides/google-play).
- **REST API actions:** grants, refunds, cancels, extensions and deferrals.

Store notifications about a purchase FullRevenue has never seen are stored but not applied, unless the app's **Track new purchases from server-to-server notifications** setting is on. The purchase appears when the device posts its receipt.

## Money in events<a class="h-anchor" href="#money-in-events" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#money-in-events}
`price` (USD) and `price_in_purchased_currency` carry money only on `INITIAL_PURCHASE`, `RENEWAL`, `NON_RENEWING_PURCHASE`, `REFUND_REVERSED` and refunds (negative). Other events report 0. A free trial start reports 0. `price` is converted to USD at the exchange rate of the purchase date: the ECB reference rate for the about 30 currencies the ECB publishes (the last business day before it on weekends and holidays), and the [currency-api](https://github.com/fawazahmed0/exchange-api) daily rate for every other currency.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Webhooks](/docs/guides/webhooks)
- [Customers and app user IDs](/docs/concepts/customers-and-app-user-ids)
- [Test Store](/docs/guides/test-store): produce each event on purpose
