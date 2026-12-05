---
title: "What does the Google Play notification SUBSCRIPTION_EXPIRED mean?"
description: "SUBSCRIPTION_EXPIRED (13) means a subscription has expired. Confirm the state is expired, then remove the entitlement."
url: https://up.vocostar.com/docs/notifications/google-subscription-expired
---

# What does the Google Play notification SUBSCRIPTION_EXPIRED mean?

The Google Play notification SUBSCRIPTION_EXPIRED means a subscription has run out and the customer should lose access.

## Quick facts

| | |
|---|---|
| Notification | `subscriptionNotification.notificationType` 13, `SUBSCRIPTION_EXPIRED` |
| Where | Google Play real-time developer notifications (Pub/Sub, `DeveloperNotification`) |
| Sent by | Google Play, as a Cloud Pub/Sub push to your endpoint |
| What Google says | A subscription has expired. |

## What triggers it

- The paid period ended after a cancellation, or account hold ran out.
- The subscription resource has `subscriptionState` `SUBSCRIPTION_STATE_EXPIRED` and `expiryTime` in the past.
- A revoked subscription also reads as expired.

## What your server should do

1. Do not trust the message for the state. Google says a notification only tells you the purchase state changed; call the Google Play Developer API (`purchases.subscriptionsv2.get`) with the purchase token to get the full state.
2. Confirm `subscriptionState` is `SUBSCRIPTION_STATE_EXPIRED`, then remove the entitlement.
3. Mark the purchase as no longer valid in your backend.
4. Keep the customer's data, since they can resubscribe, which is a new purchase.
5. Answer 2xx once you have handled the message, and skip a `messageId` you have seen: Google recommends checking the uniqueness of message IDs so a redelivery does not make a second API call.

## Example

```javascript
// A Pub/Sub push body: the notification is base64 JSON in message.data.
const body = { message: { messageId: "136969346945", data: Buffer.from(JSON.stringify({"version":"1.0","packageName":"com.example.app","eventTimeMillis":"1790800914000","subscriptionNotification":{"version":"1.0","notificationType":13,"purchaseToken":"PURCHASE_TOKEN"}})).toString("base64") } };

function decide(body) {
  const n = JSON.parse(Buffer.from(body.message.data, "base64").toString("utf8"));
  if (!(n.subscriptionNotification?.notificationType === 13)) return "ignore";
  return "confirm the state, remove the entitlement";
}

console.log(decide(body));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `remove the entitlement` (checked 2026-10-03).*

## How FullRevenue handles it

FullRevenue answers every handled message with 2xx and every temporary failure with 5xx so Pub/Sub redelivers it. For subscription types it re-reads the subscription from Google with `purchases.subscriptionsv2.get` and applies that state, and it acknowledges a new purchase if the app has not. A purchase FullRevenue has not seen is applied only when the app's **Track new purchases from server-to-server notifications** setting is on. FullRevenue stores the purchase as ended and as unsubscribed (a `CANCELLATION` if none had been sent). The `EXPIRATION` event is recorded once by the scheduler when access, grace included, has ended, with the reason from the stored state.

## Related

- [What does the Google Play notification SUBSCRIPTION_CANCELED mean?](https://up.vocostar.com/docs/notifications/google-subscription-canceled.md)
- [What does the Google Play notification SUBSCRIPTION_ON_HOLD mean?](https://up.vocostar.com/docs/notifications/google-subscription-on-hold.md)
- [What does the Google Play notification SUBSCRIPTION_PURCHASED mean?](https://up.vocostar.com/docs/notifications/google-subscription-purchased.md)
- [Which webhook events does FullRevenue send?](https://up.vocostar.com/docs/api/webhook-events.md)
- [Set up Google Play notifications in FullRevenue](https://up.vocostar.com/docs/guides/google-play.md)

## Source

- [Google: Real-time developer notifications reference guide](https://developer.android.com/google/play/billing/rtdn-reference)
- [Google: Subscription lifecycle](https://developer.android.com/google/play/billing/lifecycle/subscriptions)
- [FullRevenue server: stores/google/notifications.ts (how the message is received)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/google/notifications.ts)
- [FullRevenue server: stores/google/sync.ts (how the purchase is re-read and applied)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/google/sync.ts)
- [FullRevenue server: stores/google/map.ts (how Google's state becomes a stored purchase)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/google/map.ts)
- [FullRevenue core: events.ts (how a change becomes a webhook event)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)
- [FullRevenue server: services/tick.ts (the scheduled EXPIRATION)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/tick.ts)

Checked: 2026-10-03
