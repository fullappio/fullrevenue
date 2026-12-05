---
title: "How do I connect my Stripe account without a restricted key?"
description: "Connect with Stripe links your own Stripe account to FullRevenue through Stripe Connect in two clicks. Payments go to your account, FullRevenue takes no fee, and events arrive without a webhook to set up."
url: https://up.vocostar.com/docs/guides/stripe-connect
---

# How do I connect my Stripe account without a restricted key?

Select **Connect with Stripe** on your Stripe app and allow FullRevenue in Stripe. FullRevenue then reads your purchases and creates checkouts in your Stripe account through Stripe Connect. You copy no keys and set up no webhook.

**Connect with Stripe is not available on FullRevenue Cloud yet.** There, the button is greyed out: paste a [restricted key](https://up.vocostar.com/docs/guides/stripe.md#save-a-restricted-api-key) and add the [webhook endpoint with its signing secret](https://up.vocostar.com/docs/guides/stripe.md#3-add-the-webhook-endpoint) instead. It works on a self-hosted server whose operator has set up a Stripe Connect platform ([below](#if-the-button-is-greyed-out)).

## What it means for your money
- Your Stripe account stays yours. It is a Standard connected account: you keep your Stripe Dashboard, your payouts and your Stripe fees.
- Web checkouts are charged on your account directly.
- **FullRevenue takes no fee** on these payments.

## Connect
1. Open your Stripe app (**Apps**, or **Web > Add web provider**) and find **Stripe account**.
2. Pick **Live** or **Test** mode. A test-mode connection records sandbox purchases, so you can try purchase links and funnels with Stripe's test cards.
3. Select **Connect with Stripe**, sign in to Stripe and select **Connect**. Stripe sends you back to FullRevenue.

No Stripe account yet? Select **Create one through FullRevenue**: Stripe walks you through creating one, and you come back connected. Until Stripe's onboarding is finished, the app page says the account cannot take payments yet, with a button to continue in Stripe. An existing account you connected that cannot take payments yet is finished in your Stripe Dashboard; the app page links to it.

The page then shows **Connected with Stripe Connect** with the account (`acct_…abcd`) and the mode. **Check connection** reads your account to confirm access.

## What works on the connected account
Everything a restricted key does: purchases posted to `/v1/receipts`, [web products](https://up.vocostar.com/docs/guides/web-billing.md), the hosted checkout, [purchase links](https://up.vocostar.com/docs/guides/purchase-links.md), [funnels](https://up.vocostar.com/docs/guides/funnels.md), [web discounts](https://up.vocostar.com/docs/guides/web-discounts.md), refunds you make in Stripe, and the customer portal link in [payment recovery](https://up.vocostar.com/docs/guides/payment-recovery.md) emails.

Your account's events (renewals, failed payments, cancellations, refunds) reach FullRevenue through Stripe Connect. If you added a webhook endpoint for this app before connecting, you can delete it in Stripe.

## Disconnect
- In FullRevenue: **Disconnect** on the app page. FullRevenue asks Stripe to remove its access and forgets the account.
- In Stripe: remove FullRevenue under **Settings > Connected accounts / apps**. FullRevenue learns it from Stripe and the app page says **Disconnected in Stripe**.

After a disconnect, purchases already recorded stay. Checkouts stop until you connect again or add a restricted key.

## If the button is greyed out
The server you use has no Stripe Connect platform. FullRevenue Cloud has none yet. On a self-hosted server, its operator needs a Stripe Connect platform of their own and these settings:

| Variable | What |
|---|---|
| `FULLREVENUE_STRIPE_CONNECT_CLIENT_ID` | The platform's OAuth client id (`ca_…`) |
| `FULLREVENUE_STRIPE_CONNECT_SECRET_KEY` | The platform's secret key |
| `FULLREVENUE_STRIPE_CONNECT_TEST_SECRET_KEY` | Optional: its test-mode key, to allow test-mode connections |
| `FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET` | The signing secret of its Connect webhook endpoint `https://<your server>/v1/notifications/stripe-connect` (comma-separated for a live and a test endpoint) |

The platform's OAuth redirect URI is `https://<your dashboard>/connect/stripe`. Until then, use a [restricted key](https://up.vocostar.com/docs/guides/stripe.md): it keeps working exactly as before.
