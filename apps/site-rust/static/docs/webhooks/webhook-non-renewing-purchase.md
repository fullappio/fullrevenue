---
title: "What does the FullRevenue webhook event NON_RENEWING_PURCHASE mean?"
description: "NON_RENEWING_PURCHASE is sent for a one-time purchase: a consumable, non-consumable or lifetime product. Deliver the item once."
url: https://up.vocostar.com/docs/webhooks/webhook-non-renewing-purchase
---

# What does the FullRevenue webhook event NON_RENEWING_PURCHASE mean?

The FullRevenue webhook event NON_RENEWING_PURCHASE means a customer made a one-time purchase that does not renew.

## Quick facts

| | |
|---|---|
| Event | `NON_RENEWING_PURCHASE` |
| Where | FullRevenue webhook (`event.type`), RevenueCat's webhook format |
| Sent to | Every enabled webhook whose filters match |
| What it means | A one-time purchase: consumable, non-consumable or lifetime. |

## When it is sent

- A one-time transaction is recorded for the first time.
- Consumables, non-consumables, non-renewing subscriptions and lifetime products all use this type.
- A refund of it is a `CANCELLATION` with `cancel_reason: CUSTOMER_SUPPORT`.

## What your server should do

1. Deliver the item or grant the entitlement. For a consumable, credit it once, keyed on `transaction_id`.
2. Count the revenue from `price`.
3. If `expiration_at_ms` is null the entitlement is for life.
4. Deduplicate on `event.id`: deliveries can repeat, because anything but HTTP 200 is retried after 5, 10, 20, 40 and 80 minutes.

## Example

```javascript
import { createHmac, timingSafeEqual } from "node:crypto";

// X-RevenueCat-Webhook-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256 of "<t>.<raw body>">
function verify(rawBody, header, secret, toleranceSeconds = 300) {
  const m = /^t=(\d+),v1=([0-9a-f]{64})$/.exec(header ?? "");
  if (!m || Math.abs(Date.now() / 1000 - Number(m[1])) > toleranceSeconds) return false;
  const expected = createHmac("sha256", secret).update(`${m[1]}.${rawBody}`).digest();
  return timingSafeEqual(expected, Buffer.from(m[2], "hex"));
}

// Sign a sample delivery the way FullRevenue does, then handle it.
const secret = "whsec_test_secret";
const rawBody = JSON.stringify({ api_version: "1.0", event: {"id":"66339910-3BFF-49F4-B873-D1283D673DE2","type":"NON_RENEWING_PURCHASE","app_user_id":"user_1","product_id":"coins_100","transaction_id":"2000000123456789","expiration_at_ms":null} });
const t = Math.floor(Date.now() / 1000);
const header = `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${rawBody}`).digest("hex")}`;

const seen = new Set(); // use a database table in production

function handle(rawBody, header) {
  if (!verify(rawBody, header, secret)) return "401 bad signature";
  const { event } = JSON.parse(rawBody);
  if (seen.has(event.id)) return "200 duplicate";
  seen.add(event.id);
  if (event.type !== "NON_RENEWING_PURCHASE") return "200 ignored";
  return "deliver " + event.product_id + " once for transaction " + event.transaction_id;
}

console.log(handle(rawBody, header));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `deliver coins_100 once` (checked 2026-10-03).*

## How FullRevenue produces it

`diffNonSubscription` returns `NON_RENEWING_PURCHASE` for a transaction it has not stored, and adds a `CANCELLATION` when that first sighting is already refunded.

## Related

- [What does the FullRevenue webhook event CANCELLATION mean?](https://up.vocostar.com/docs/webhooks/webhook-cancellation.md)
- [What does the FullRevenue webhook event REFUND_REVERSED mean?](https://up.vocostar.com/docs/webhooks/webhook-refund-reversed.md)
- [What does the FullRevenue webhook event INITIAL_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-initial-purchase.md)
- [NON_RENEWING_PURCHASE fields and a recorded example payload](https://up.vocostar.com/docs/api/webhook-events.md#non_renewing_purchase)
- [Webhooks guide: set up, verify and test](https://up.vocostar.com/docs/guides/webhooks.md)

## Source

- [FullRevenue docs: which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events)
- [RevenueCat: webhook event types and fields (the format FullRevenue follows)](https://www.revenuecat.com/docs/integrations/webhooks/event-types-and-fields)
- [FullRevenue core: events.ts (the event types and the rules that derive them)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)
- [FullRevenue server: services/events.ts (how an event is recorded and delivered)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/events.ts)
- [FullRevenue server: services/purchases.ts (where store changes become events)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/purchases.ts)

Checked: 2026-10-03
