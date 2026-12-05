---
title: "What does the FullRevenue webhook event SUBSCRIPTION_EXTENDED mean?"
description: "SUBSCRIPTION_EXTENDED is sent when a period got longer without a new payment: an App Store renewal extension or a Google Play deferral. Extend access to the new date."
url: https://up.vocostar.com/docs/webhooks/webhook-subscription-extended
---

# What does the FullRevenue webhook event SUBSCRIPTION_EXTENDED mean?

The FullRevenue webhook event SUBSCRIPTION_EXTENDED means a subscription's current period was made longer without a payment.

## Quick facts

| | |
|---|---|
| Event | `SUBSCRIPTION_EXTENDED` |
| Where | FullRevenue webhook (`event.type`), RevenueCat's webhook format |
| Sent to | Every enabled webhook whose filters match |
| What it means | The current period got longer without a new payment: an App Store renewal extension or a Google Play deferral. |

## When it is sent

- On the App Store, your server extended the renewal date (`RENEWAL_EXTENDED`).
- On Google Play, your server deferred billing (`SUBSCRIPTION_DEFERRED`).
- The period start does not change, only `expiration_at_ms` moves later. `price` is 0.

## What your server should do

1. Extend access to the new `expiration_at_ms`.
2. Do not count revenue: no money moved.
3. Record why the extension was given.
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
const rawBody = JSON.stringify({ api_version: "1.0", event: {"id":"66339910-3BFF-49F4-B873-D1283D673DE2","type":"SUBSCRIPTION_EXTENDED","app_user_id":"user_1","product_id":"pro_monthly","expiration_at_ms":1793392914000,"price":0} });
const t = Math.floor(Date.now() / 1000);
const header = `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${rawBody}`).digest("hex")}`;

const seen = new Set(); // use a database table in production

function handle(rawBody, header) {
  if (!verify(rawBody, header, secret)) return "401 bad signature";
  const { event } = JSON.parse(rawBody);
  if (seen.has(event.id)) return "200 duplicate";
  seen.add(event.id);
  if (event.type !== "SUBSCRIPTION_EXTENDED") return "200 ignored";
  return "extend access to " + new Date(event.expiration_at_ms).toISOString().slice(0, 10) + ", no revenue";
}

console.log(handle(rawBody, header));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `no revenue` (checked 2026-10-03).*

## How FullRevenue produces it

`diffSubscription` returns `SUBSCRIPTION_EXTENDED` when the end date moves later while the period start is unchanged. A refund taken back is excluded, because that is `REFUND_REVERSED`.

## Related

- [What does the FullRevenue webhook event RENEWAL mean?](https://up.vocostar.com/docs/webhooks/webhook-renewal.md)
- [What does the FullRevenue webhook event SUBSCRIPTION_PAUSED mean?](https://up.vocostar.com/docs/webhooks/webhook-subscription-paused.md)
- [What does the FullRevenue webhook event INITIAL_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-initial-purchase.md)
- [SUBSCRIPTION_EXTENDED fields and a recorded example payload](https://up.vocostar.com/docs/api/webhook-events.md#subscription_extended)
- [Webhooks guide: set up, verify and test](https://up.vocostar.com/docs/guides/webhooks.md)

## Source

- [FullRevenue docs: which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events)
- [RevenueCat: webhook event types and fields (the format FullRevenue follows)](https://www.revenuecat.com/docs/integrations/webhooks/event-types-and-fields)
- [FullRevenue core: events.ts (the event types and the rules that derive them)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)
- [FullRevenue server: services/events.ts (how an event is recorded and delivered)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/events.ts)
- [FullRevenue server: services/purchases.ts (where store changes become events)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/purchases.ts)

Checked: 2026-10-03
