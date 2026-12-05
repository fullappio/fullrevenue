---
title: "What does the FullRevenue webhook event TEMPORARY_ENTITLEMENT_GRANT mean?"
description: "TEMPORARY_ENTITLEMENT_GRANT is accepted in a webhook filter but FullRevenue never sends it, because it never grants access it has not verified with the store."
url: https://up.vocostar.com/docs/webhooks/webhook-temporary-entitlement-grant
---

# What does the FullRevenue webhook event TEMPORARY_ENTITLEMENT_GRANT mean?

The FullRevenue webhook event TEMPORARY_ENTITLEMENT_GRANT is never sent, because FullRevenue never grants access that the store has not verified.

## Quick facts

| | |
|---|---|
| Event | `TEMPORARY_ENTITLEMENT_GRANT` |
| Where | FullRevenue webhook (`event.type`), RevenueCat's webhook format |
| Sent to | No webhook: it is never sent |
| Fields that are specific to it | none |
| What it means | A RevenueCat event type for access granted without a verified purchase, during a store outage. FullRevenue accepts it in a webhook's `event_types` filter and never sends it. |

## When it is sent

- RevenueCat sends it when it grants a temporary entitlement while a store is down.
- FullRevenue never has that fact: it does not grant access it has not verified with the store.
- During a store outage the SDK keeps the purchase and grants access on the device from the offline entitlement mapping.

## What your server should do

1. Do not wait for this event. Your handler may keep a case for it so a RevenueCat handler still compiles.
2. If you migrate from RevenueCat, remove any logic that depends on it, or keep it as a no-op.
3. Use the offline entitlements guide for how access works during an outage.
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
const rawBody = JSON.stringify({ api_version: "1.0", event: {"id":"66339910-3BFF-49F4-B873-D1283D673DE2","type":"TEMPORARY_ENTITLEMENT_GRANT","app_user_id":"user_1","product_id":"pro_monthly"} });
const t = Math.floor(Date.now() / 1000);
const header = `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${rawBody}`).digest("hex")}`;

const seen = new Set(); // use a database table in production

function handle(rawBody, header) {
  if (!verify(rawBody, header, secret)) return "401 bad signature";
  const { event } = JSON.parse(rawBody);
  if (seen.has(event.id)) return "200 duplicate";
  seen.add(event.id);
  if (event.type !== "TEMPORARY_ENTITLEMENT_GRANT") return "200 ignored";
  return "no-op, FullRevenue never sends this";
}

console.log(handle(rawBody, header));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `no-op` (checked 2026-10-03).*

## How FullRevenue produces it

The type is in `EVENT_TYPES` so a filter that names it is valid, and in `NEVER_SENT_EVENT_TYPES` so nothing produces it. That makes 19 of RevenueCat's 21 event types sent.

## Related

- [What does the FullRevenue webhook event INVOICE_ISSUANCE mean?](https://up.vocostar.com/docs/webhooks/webhook-invoice-issuance.md)
- [What does the FullRevenue webhook event INITIAL_PURCHASE mean?](https://up.vocostar.com/docs/webhooks/webhook-initial-purchase.md)
- [What does the FullRevenue webhook event TEST mean?](https://up.vocostar.com/docs/webhooks/webhook-test.md)
- [Which webhook events FullRevenue sends, and the two it never sends](https://up.vocostar.com/docs/api/webhook-events.md)
- [Webhooks guide: set up, verify and test](https://up.vocostar.com/docs/guides/webhooks.md)

## Source

- [FullRevenue docs: which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events)
- [RevenueCat: webhook event types and fields (the format FullRevenue follows)](https://www.revenuecat.com/docs/integrations/webhooks/event-types-and-fields)
- [FullRevenue core: events.ts (the event types and the rules that derive them)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)

Checked: 2026-10-03
