---
title: "What do FullRevenue webhook events mean?"
description: "One page per FullRevenue webhook event type: when it is sent, what your server should do with it, how FullRevenue derives it from the store's data, and a webhook handler you can run."
url: https://up.vocostar.com/docs/webhooks
---

# What do FullRevenue webhook events mean?

Each page below answers one webhook event in a sentence, then gives when it is sent, what your server should do, a handler you can run and the rule in FullRevenue's code that produces it (21 pages). Every field of every event, with a recorded payload, is in [which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events.md).

## The 21 event types

RevenueCat's webhook event types, the same names and fields on FullRevenue. Two are accepted in a filter but never sent.

- [What does the FullRevenue webhook event INITIAL_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-initial-purchase.md)
- [What does the FullRevenue webhook event RENEWAL mean?](https://up.vocostar.com/docs/webhooks/webhook-renewal.md)
- [What does the FullRevenue webhook event CANCELLATION mean?](https://up.vocostar.com/docs/webhooks/webhook-cancellation.md)
- [What does the FullRevenue webhook event UNCANCELLATION mean?](https://up.vocostar.com/docs/webhooks/webhook-uncancellation.md)
- [What does the FullRevenue webhook event NON_RENEWING_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-non-renewing-purchase.md)
- [What does the FullRevenue webhook event SUBSCRIPTION_PAUSED mean?](https://up.vocostar.com/docs/webhooks/webhook-subscription-paused.md)
- [What does the FullRevenue webhook event EXPIRATION mean?](https://up.vocostar.com/docs/webhooks/webhook-expiration.md)
- [What does the FullRevenue webhook event BILLING_ISSUE mean?](https://up.vocostar.com/docs/webhooks/webhook-billing-issue.md)
- [What does the FullRevenue webhook event PRODUCT_CHANGE mean?](https://up.vocostar.com/docs/webhooks/webhook-product-change.md)
- [What does the FullRevenue webhook event SUBSCRIPTION_EXTENDED mean?](https://up.vocostar.com/docs/webhooks/webhook-subscription-extended.md)
- [What does the FullRevenue webhook event REFUND_REVERSED mean?](https://up.vocostar.com/docs/webhooks/webhook-refund-reversed.md)
- [What does the FullRevenue webhook event TRANSFER mean?](https://up.vocostar.com/docs/webhooks/webhook-transfer.md)
- [What does the FullRevenue webhook event TEST mean?](https://up.vocostar.com/docs/webhooks/webhook-test.md)
- [What does the FullRevenue webhook event VIRTUAL_CURRENCY_TRANSACTION mean?](https://up.vocostar.com/docs/webhooks/webhook-virtual-currency-transaction.md)
- [What does the FullRevenue webhook event EXPERIMENT_ENROLLMENT mean?](https://up.vocostar.com/docs/webhooks/webhook-experiment-enrollment.md)
- [What does the FullRevenue webhook event PURCHASE_REDEEMED mean?](https://up.vocostar.com/docs/webhooks/webhook-purchase-redeemed.md)
- [What does the FullRevenue webhook event SUBSCRIBER_ALIAS mean?](https://up.vocostar.com/docs/webhooks/webhook-subscriber-alias.md)
- [What does the FullRevenue webhook event PRICE_INCREASE_CONSENT_REQUIRED mean?](https://up.vocostar.com/docs/webhooks/webhook-price-increase-consent-required.md)
- [What does the FullRevenue webhook event PRICE_INCREASE_CONSENT_APPROVED mean?](https://up.vocostar.com/docs/webhooks/webhook-price-increase-consent-approved.md)
- [What does the FullRevenue webhook event TEMPORARY_ENTITLEMENT_GRANT mean?](https://up.vocostar.com/docs/webhooks/webhook-temporary-entitlement-grant.md)
- [What does the FullRevenue webhook event INVOICE_ISSUANCE mean?](https://up.vocostar.com/docs/webhooks/webhook-invoice-issuance.md)
