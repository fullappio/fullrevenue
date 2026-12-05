---
title: "What does the FullRevenue webhook event VIRTUAL_CURRENCY_TRANSACTION mean?"
description: "VIRTUAL_CURRENCY_TRANSACTION is sent when an in-app currency was credited because a purchase was recorded or a rewarded ad was verified. Credit it in your game once."
url: https://up.vocostar.com/docs/webhooks/webhook-virtual-currency-transaction
---

# What does the FullRevenue webhook event VIRTUAL_CURRENCY_TRANSACTION mean?

The FullRevenue webhook event VIRTUAL_CURRENCY_TRANSACTION means a customer was credited with an in-app currency.

## Quick facts

| | |
|---|---|
| Event | `VIRTUAL_CURRENCY_TRANSACTION` |
| Where | FullRevenue webhook (`event.type`), RevenueCat's webhook format |
| Sent to | Every enabled webhook whose filters match |
| Fields that are specific to it | `source` |
| What it means | An in-app currency was credited because a purchase of a granting product was recorded (`source: in_app_purchase`), or because a rewarded ad was verified and a reward rule granted currency (`source: ad_reward`, a FullRevenue extension). Not sent for adjustments made through the API. |

## When it is sent

- A purchase of a product that grants currency was recorded (`source: in_app_purchase`).
- A rewarded ad was verified and a reward rule granted currency (`source: ad_reward`). For that source, `product_id` and `store` are null.
- Adjustments you make through the API do not send it.

## What your server should do

1. Credit the currency once, keyed on `event.id` or the transaction ID.
2. Branch on `source` if you treat ad rewards differently from purchases.
3. Do not treat it as revenue: the purchase has its own event.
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
const rawBody = JSON.stringify({ api_version: "1.0", event: {"id":"66339910-3BFF-49F4-B873-D1283D673DE2","type":"VIRTUAL_CURRENCY_TRANSACTION","app_user_id":"user_1","product_id":"pro_monthly","source":"in_app_purchase"} });
const t = Math.floor(Date.now() / 1000);
const header = `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${rawBody}`).digest("hex")}`;

const seen = new Set(); // use a database table in production

function handle(rawBody, header) {
  if (!verify(rawBody, header, secret)) return "401 bad signature";
  const { event } = JSON.parse(rawBody);
  if (seen.has(event.id)) return "200 duplicate";
  seen.add(event.id);
  if (event.type !== "VIRTUAL_CURRENCY_TRANSACTION") return "200 ignored";
  return "credit the currency once, source " + event.source;
}

console.log(handle(rawBody, header));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `source in_app_purchase` (checked 2026-10-03).*

## How FullRevenue produces it

`recordRawEvent` records it from `services/virtual-currencies.ts` when a granting purchase is applied, and from the ad reward service when a reward callback is verified. It uses its own field set: the common fields plus the currency fields.

## Related

- [What does the FullRevenue webhook event NON_RENEWING_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-non-renewing-purchase.md)
- [What does the FullRevenue webhook event INITIAL_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-initial-purchase.md)
- [What does the FullRevenue webhook event RENEWAL mean?](https://up.vocostar.com/docs/webhooks/webhook-renewal.md)
- [VIRTUAL_CURRENCY_TRANSACTION fields and a recorded example payload](https://up.vocostar.com/docs/api/webhook-events.md#virtual_currency_transaction)
- [Webhooks guide: set up, verify and test](https://up.vocostar.com/docs/guides/webhooks.md)

## Source

- [FullRevenue docs: which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events)
- [RevenueCat: webhook event types and fields (the format FullRevenue follows)](https://www.revenuecat.com/docs/integrations/webhooks/event-types-and-fields)
- [FullRevenue core: events.ts (the event types and the rules that derive them)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)
- [FullRevenue server: services/virtual-currencies.ts](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/virtual-currencies.ts)
- [FullRevenue server: services/events.ts (how an event is recorded and delivered)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/events.ts)

Checked: 2026-10-03
