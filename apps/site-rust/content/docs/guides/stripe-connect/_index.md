+++
title = "How do I connect my Stripe account without a restricted key?"
description = "Connect with Stripe links your own Stripe account to FullRevenue through Stripe Connect in two clicks."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "stripe-connect"
path = "/docs/guides/stripe-connect"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I connect my Stripe account without a restricted key? {#how-do-i-connect-my-stripe-account-without-a-restricted-key}

Select **Connect with Stripe** on your Stripe app and allow FullRevenue in Stripe. FullRevenue then reads your purchases and creates checkouts in your Stripe account through Stripe Connect. You copy no keys and set up no webhook.

**Connect with Stripe is not available on FullRevenue Cloud yet.** There, the button is greyed out: paste a [restricted key](/docs/guides/stripe#save-a-restricted-api-key) and add the [webhook endpoint with its signing secret](/docs/guides/stripe#3-add-the-webhook-endpoint) instead. It works on a self-hosted server whose operator has set up a Stripe Connect platform ([below](#if-the-button-is-greyed-out)).

## What it means for your money<a class="h-anchor" href="#what-it-means-for-your-money" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-it-means-for-your-money}
- Your Stripe account stays yours. It is a Standard connected account: you keep your Stripe Dashboard, your payouts and your Stripe fees.
- Web checkouts are charged on your account directly.
- **FullRevenue takes no fee** on these payments.

## Connect<a class="h-anchor" href="#connect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#connect}
1. Open your Stripe app (**Apps**, or **Web > Add web provider**) and find **Stripe account**.
2. Pick **Live** or **Test** mode. A test-mode connection records sandbox purchases, so you can try purchase links and funnels with Stripe's test cards.
3. Select **Connect with Stripe**, sign in to Stripe and select **Connect**. Stripe sends you back to FullRevenue.

No Stripe account yet? Select **Create one through FullRevenue**: Stripe walks you through creating one, and you come back connected. Until Stripe's onboarding is finished, the app page says the account cannot take payments yet, with a button to continue in Stripe. An existing account you connected that cannot take payments yet is finished in your Stripe Dashboard; the app page links to it.

The page then shows **Connected with Stripe Connect** with the account (`acct_…abcd`) and the mode. **Check connection** reads your account to confirm access.

## What works on the connected account<a class="h-anchor" href="#what-works-on-the-connected-account" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-works-on-the-connected-account}
Everything a restricted key does: purchases posted to `/v1/receipts`, [web products](/docs/guides/web-billing), the hosted checkout, [purchase links](/docs/guides/purchase-links), [funnels](/docs/guides/funnels), [web discounts](/docs/guides/web-discounts), refunds you make in Stripe, and the customer portal link in [payment recovery](/docs/guides/payment-recovery) emails.

Your account's events (renewals, failed payments, cancellations, refunds) reach FullRevenue through Stripe Connect. If you added a webhook endpoint for this app before connecting, you can delete it in Stripe.

## Disconnect<a class="h-anchor" href="#disconnect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#disconnect}
- In FullRevenue: **Disconnect** on the app page. FullRevenue asks Stripe to remove its access and forgets the account.
- In Stripe: remove FullRevenue under **Settings > Connected accounts / apps**. FullRevenue learns it from Stripe and the app page says **Disconnected in Stripe**.

After a disconnect, purchases already recorded stay. Checkouts stop until you connect again or add a restricted key.

## If the button is greyed out<a class="h-anchor" href="#if-the-button-is-greyed-out" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#if-the-button-is-greyed-out}
The server you use has no Stripe Connect platform. FullRevenue Cloud has none yet. On a self-hosted server, its operator needs a Stripe Connect platform of their own and these settings:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>What</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>FULLREVENUE_STRIPE_CONNECT_CLIENT_ID</code></td>
<td>The platform's OAuth client id (<code>ca_…</code>)</td>
</tr>
<tr>
<td><code>FULLREVENUE_STRIPE_CONNECT_SECRET_KEY</code></td>
<td>The platform's secret key</td>
</tr>
<tr>
<td><code>FULLREVENUE_STRIPE_CONNECT_TEST_SECRET_KEY</code></td>
<td>Optional: its test-mode key, to allow test-mode connections</td>
</tr>
<tr>
<td><code>FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET</code></td>
<td>The signing secret of its Connect webhook endpoint <code>https://&lt;your server&gt;/v1/notifications/stripe-connect</code> (comma-separated for a live and a test endpoint)</td>
</tr>
</tbody>
</table></div>

The platform's OAuth redirect URI is `https://<your dashboard>/connect/stripe`. Until then, use a [restricted key](/docs/guides/stripe): it keeps working exactly as before.
