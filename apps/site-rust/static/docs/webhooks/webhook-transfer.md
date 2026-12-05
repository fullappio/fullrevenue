---
title: "What does the FullRevenue webhook event TRANSFER mean?"
description: "TRANSFER is sent when a purchase moved to another customer because that customer restored it. transferred_from and transferred_to list the app user ids. Move the entitlement."
url: https://up.vocostar.com/docs/webhooks/webhook-transfer
---

# What does the FullRevenue webhook event TRANSFER mean?

The FullRevenue webhook event TRANSFER means a purchase moved from one customer to another because the second customer restored it.

## Quick facts

| | |
|---|---|
| Event | `TRANSFER` |
| Where | FullRevenue webhook (`event.type`), RevenueCat's webhook format |
| Sent to | Every enabled webhook whose filters match |
| Fields that are specific to it | `transferred_from`, `transferred_to` |
| What it means | A purchase moved to another customer because that customer restored it (transfer behaviour `transfer` or `transfer_if_no_active`). |

## When it is sent

- A customer restored purchases on a new app user id, and the project's transfer behaviour moves the purchase to that id.
- `transferred_from` and `transferred_to` list the app user ids of both customers.
- Besides these, the event has only `store` and `environment` and the subscriber attributes.

## What your server should do

1. Move the entitlement in your own database from the `transferred_from` ids to the `transferred_to` ids.
2. Do not treat it as a purchase: no money moves.
3. Check the project's transfer behaviour if transfers surprise you.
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
const rawBody = JSON.stringify({ api_version: "1.0", event: {"id":"66339910-3BFF-49F4-B873-D1283D673DE2","type":"TRANSFER","app_user_id":"user_1","product_id":"pro_monthly","transferred_from":["$RCAnonymousID:a"],"transferred_to":["user_1"]} });
const t = Math.floor(Date.now() / 1000);
const header = `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${rawBody}`).digest("hex")}`;

const seen = new Set(); // use a database table in production

function handle(rawBody, header) {
  if (!verify(rawBody, header, secret)) return "401 bad signature";
  const { event } = JSON.parse(rawBody);
  if (seen.has(event.id)) return "200 duplicate";
  seen.add(event.id);
  if (event.type !== "TRANSFER") return "200 ignored";
  return "move the entitlement from " + event.transferred_from.join(",") + " to " + event.transferred_to.join(",");
}

console.log(handle(rawBody, header));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `from $RCAnonymousID:a to user_1` (checked 2026-10-03).*

## How FullRevenue produces it

When a purchase's owner changes, `recordTransfer` in `services/purchases.ts` records `TRANSFER` with the app user ids of both customers. A transfer made through the customer-extras API records it too.

## Related

- [What does the FullRevenue webhook event SUBSCRIBER_ALIAS mean?](https://up.vocostar.com/docs/webhooks/webhook-subscriber-alias.md)
- [What does the FullRevenue webhook event PURCHASE_REDEEMED mean?](https://up.vocostar.com/docs/webhooks/webhook-purchase-redeemed.md)
- [What does the FullRevenue webhook event INITIAL_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-initial-purchase.md)
- [TRANSFER fields and a recorded example payload](https://up.vocostar.com/docs/api/webhook-events.md#transfer)
- [Webhooks guide: set up, verify and test](https://up.vocostar.com/docs/guides/webhooks.md)

## Source

- [FullRevenue docs: which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events)
- [RevenueCat: webhook event types and fields (the format FullRevenue follows)](https://www.revenuecat.com/docs/integrations/webhooks/event-types-and-fields)
- [FullRevenue core: events.ts (the event types and the rules that derive them)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)
- [FullRevenue server: services/purchases.ts (where store changes become events)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/purchases.ts)
- [FullRevenue server: services/events.ts (how an event is recorded and delivered)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/events.ts)

Checked: 2026-10-03
