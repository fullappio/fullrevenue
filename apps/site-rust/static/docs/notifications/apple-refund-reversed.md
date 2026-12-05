---
title: "What does the App Store notification REFUND_REVERSED mean?"
description: "REFUND_REVERSED means Apple reversed a refund after a customer dispute. Reinstate the access or item you revoked. A subscription's renewal date does not change."
url: https://up.vocostar.com/docs/notifications/apple-refund-reversed
---

# What does the App Store notification REFUND_REVERSED mean?

The App Store notification REFUND_REVERSED means Apple took back a refund it had granted, after a dispute by the customer.

## Quick facts

| | |
|---|---|
| Notification | `notificationType` `REFUND_REVERSED` |
| Where | App Store Server Notifications v2 (`responseBodyV2DecodedPayload`) |
| Sent by | The App Store server, to your notification URL |
| What Apple says | The App Store reversed a refund it granted, because of a dispute the customer raised. If your app revoked content because of the refund, it needs to restore it. |

## What triggers it

- The customer disputed a refund and Apple reversed it.
- It applies to every product type. For auto-renewable subscriptions the renewal date stays the same.
- You will have seen a `REFUND` for the same transaction earlier.

## What your server should do

1. Verify the `signedPayload` with Apple's App Store Server Library (`SignedDataVerifier.verifyAndDecodeNotification`) before you act on anything in it.
2. Restore the access or credited item that the refund removed.
3. Undo the refund record on your side so revenue reports match.
4. Match it to the earlier `REFUND` by `transactionId`.
5. Answer HTTP 200 (any code from 200 to 206) once you have stored the notification. Apple retries other answers five times, at 1, 12, 24, 48 and 72 hours after the previous attempt, so make your handler safe to run twice (the payload carries a `notificationUUID`).

## Example

```javascript
// Run on the decoded payload, after you verified Apple's signature.
const notification = {"notificationType":"REFUND_REVERSED","data":{"environment":"Sandbox","bundleId":"com.example.app"}};

function decide(n) {
  if (n.notificationType !== "REFUND_REVERSED") return "ignore";
  return "reinstate the purchase, remove the refund record";
}

console.log(decide(notification));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `reinstate the purchase` (checked 2026-10-03).*

## How FullRevenue handles it

FullRevenue verifies Apple's signature, checks the bundle ID, stores the notification and answers 200. A purchase FullRevenue has not seen is applied only when the app's **Track new purchases from server-to-server notifications** setting is on. The transaction no longer has a revocation date, so the refund time is cleared and FullRevenue sends `REFUND_REVERSED`. Its payload adds `renewal_number`, the count of renewals the subscription had gone through, as RevenueCat's sample does.

## Related

- [What does the App Store notification REFUND mean?](https://up.vocostar.com/docs/notifications/apple-refund.md)
- [What does the App Store notification REFUND_DECLINED mean?](https://up.vocostar.com/docs/notifications/apple-refund-declined.md)
- [What does the App Store notification REVOKE mean?](https://up.vocostar.com/docs/notifications/apple-revoke.md)
- [Which webhook events does FullRevenue send?](https://up.vocostar.com/docs/api/webhook-events.md)
- [Set up App Store notifications in FullRevenue](https://up.vocostar.com/docs/guides/app-store.md)

## Source

- [Apple: notificationType](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype)
- [Apple: Responding to App Store Server Notifications](https://developer.apple.com/documentation/appstoreservernotifications/responding-to-app-store-server-notifications)
- [Apple: app-store-server-library-node (SignedDataVerifier)](https://github.com/apple/app-store-server-library-node)
- [FullRevenue server: stores/apple/notifications.ts (how the notification is applied)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/apple/notifications.ts)
- [FullRevenue server: stores/apple/map.ts (how the transaction becomes a stored purchase)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/apple/map.ts)
- [FullRevenue core: events.ts (how a change becomes a webhook event)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)

Checked: 2026-10-03
