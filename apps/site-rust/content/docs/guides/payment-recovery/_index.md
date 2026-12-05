+++
title = "How do I recover subscribers whose payment failed? | FullRevenue Docs"
description = "Payment recovery emails subscribers whose renewal failed on the App Store, Google Play, Amazon or Stripe a link to fix their payment, on a schedule you set, and\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "payment-recovery"
path = "/docs/guides/payment-recovery"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I recover subscribers whose payment failed? {#how-do-i-recover-subscribers-whose-payment-failed}

When a renewal fails, the store keeps retrying the charge for days or weeks, but most customers never notice. Payment recovery emails them from your app's name with one link that opens the right place to fix the payment, and shows how much revenue came back.

## What counts as a failed payment<a class="h-anchor" href="#what-counts-as-a-failed-payment" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-counts-as-a-failed-payment}
FullRevenue opens a **case** the moment a subscription gets a billing issue, the same moment it sends the `BILLING_ISSUE` webhook:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store</th>
<th>When a case opens</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td><code>DID_FAIL_TO_RENEW</code> (billing retry, with or without a grace period)</td>
</tr>
<tr>
<td>Google Play</td>
<td><code>SUBSCRIPTION_IN_GRACE_PERIOD</code> or <code>SUBSCRIPTION_ON_HOLD</code> (account hold)</td>
</tr>
<tr>
<td>Stripe</td>
<td>The subscription goes <code>past_due</code> or <code>unpaid</code></td>
</tr>
<tr>
<td>Amazon</td>
<td>The subscription enters its grace period</td>
</tr>
<tr>
<td>Test Store</td>
<td>The <code>billing_issue</code> scenario (sandbox)</td>
</tr>
</tbody>
</table></div>

A case is **recovered** when the same subscription renews within the recovery window (30 days by default), and **lost** when the window passes or the purchase is refunded. A billing issue that is already older than the window when FullRevenue first sees it (for example in imported history) opens no case.

## Turn it on<a class="h-anchor" href="#turn-it-on" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#turn-it-on}
1. Open **Lifecycle > Payment recovery** and select **Turn on**.
2. Check the emails. There are three by default: day 0 (right away), day 3 and day 7 after the payment failed. Each has a subject, heading, body and button label. `{app}` becomes your sender name. You can add up to five emails, remove them, or change their days.
3. Set the sender name (empty: your project's name) and the recovery window (7 to 60 days).
4. Select **Send test** to get one email yourself, then **Save**.

Emails come from your app's name with your Customer Center support address as Reply-To (**Lifecycle > Support > Customer Center**). On FullRevenue Cloud they are sent through Cloudflare Email; on a self-hosted server set `FULLREVENUE_SMTP_URL` and `FULLREVENUE_PUBLIC_URL` (see [Self-hosting](/docs/guides/self-hosting)).

To try it in sandbox, tick **Also email sandbox subscribers** and fail a Test Store or Stripe test-mode renewal. Production subscribers always get emails while payment recovery is on.

## Who gets an email<a class="h-anchor" href="#who-gets-an-email" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-gets-an-email}
- Customers with an email address: the `$email` attribute, or for Stripe purchases the Stripe customer's email.
- Not customers who unsubscribed from your project's emails (payment recovery and [win-back campaigns](/docs/guides/win-back-campaigns) share one unsubscribe list).
- Only while the subscription still has a billing issue. When the store recovers the payment before an email is due, nothing is sent.
- If you turn recovery on while a case already has several emails due, it gets only the latest one.

FullRevenue sends at most 100 recovery emails a minute and 2,000 per project a day. **Send due emails** on the page sends what is due right away; the server also does this every minute.

## Where the link goes<a class="h-anchor" href="#where-the-link-goes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-the-link-goes}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store</th>
<th>The link opens</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td>The customer's Apple ID payment methods page</td>
</tr>
<tr>
<td>Google Play</td>
<td>The Play Store page of their subscription, where Google shows <strong>Fix payment</strong></td>
</tr>
<tr>
<td>Amazon</td>
<td>Amazon's Memberships and Subscriptions page</td>
</tr>
<tr>
<td>Stripe</td>
<td>A Stripe customer portal page to update the card, made when they click. If the portal is not set up in your Stripe account, the open invoice's payment page</td>
</tr>
</tbody>
</table></div>

A Stripe link opens the portal only while the case is open. After the case is lost, the link says it has expired.

For Stripe, set up the customer portal in your Stripe Dashboard (**Settings > Billing > Customer portal**). With a restricted key, give it **Customer portal: write**; with [Connect with Stripe](/docs/guides/stripe-connect) nothing else is needed.

## Customer Center<a class="h-anchor" href="#customer-center" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#customer-center}
While a customer has an open case, their customer info carries `management_url`. The RevenueCat SDKs' Customer Center opens it from **Manage subscription** for purchases it cannot manage itself.
- **App Store, Google Play, Amazon:** it opens the store's own payment page, like the email.
- **Stripe (web):** customer info can be read with your app's public key, so this link never opens the billing portal by itself. It shows **We'll email you a secure link**; the customer taps **Email me the link** and gets a link at the address on file that works once, for 30 minutes. The portal opens only from that link. At most 3 links an hour per customer and 10 per IP address.
- **No email on file:** the page says to update the payment in the account where they subscribed on the web, or to contact your support.

## Unsubscribe<a class="h-anchor" href="#unsubscribe" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#unsubscribe}
Every email has an unsubscribe link. Opening it only asks; the button unsubscribes. When your server's public URL is https, the email also has one-click `List-Unsubscribe` headers ([RFC 8058](https://www.rfc-editor.org/rfc/rfc8058)).

## The numbers<a class="h-anchor" href="#the-numbers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-numbers}
The page shows, for 7, 28 or 90 days, production or sandbox:
- **At risk now**: open cases and what their periods are worth.
- **Emails sent** and how many customers opened the link.
- **Recovered**: subscriptions that renewed after at least one email, and the **recovered revenue**. This is the money FullRevenue recovered.
- **Came back on its own**: renewals before any email went out, or with emails off.
- The list of cases, with their status, emails and revenue.

The same numbers are at `GET /v2/projects/{project_id}/payment_recovery/stats`, and the cases at `GET /v2/projects/{project_id}/payment_recovery/cases` ([API](/docs/api/extensions)).

## Webhooks and integrations<a class="h-anchor" href="#webhooks-and-integrations" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#webhooks-and-integrations}
Nothing changes: `BILLING_ISSUE`, `RENEWAL` and `EXPIRATION` go to your [webhooks](/docs/guides/webhooks) and [integrations](/docs/guides/integrations) as before. If you already email customers from Braze or Customer.io on `BILLING_ISSUE`, leave payment recovery off or turn one of them off, so customers do not get two emails.
