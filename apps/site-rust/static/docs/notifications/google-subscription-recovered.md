---
title: "What does the Google Play notification SUBSCRIPTION_RECOVERED mean?"
description: "SUBSCRIPTION_RECOVERED (1) means a subscription recovered from account hold or resumed from a pause. Restore access and extend it to the new expiry time."
url: https://up.vocostar.com/docs/notifications/google-subscription-recovered
---

# What does the Google Play notification SUBSCRIPTION_RECOVERED mean?

The Google Play notification SUBSCRIPTION_RECOVERED means a subscription came back from account hold or from a pause.

## Quick facts

| | |
|---|---|
| Notification | `subscriptionNotification.notificationType` 1, `SUBSCRIPTION_RECOVERED` |
| Where | Google Play real-time developer notifications (Pub/Sub, `DeveloperNotification`) |
| Sent by | Google Play, as a Cloud Pub/Sub push to your endpoint |
| What Google says | A subscription was recovered from account hold or resumed from a pause. |

## What triggers it

- The customer fixed their payment method during account hold, and the retried payment worked. The purchase token stays the same.
- A paused subscription resumed, at the end of the pause or because the customer resumed it by hand.
- The billing date moves to the recovery date.

## What your server should do

1. Do not trust the message for the state. Google says a notification only tells you the purchase state changed; call the Google Play Developer API (`purchases.subscriptionsv2.get`) with the purchase token to get the full state.
2. Restore access and extend it to the new `expiryTime`.
3. Remove any fix-payment or paused message in your app.
4. Do not count it as a new subscriber.
5. Answer 2xx once you have handled the message, and skip a `messageId` you have seen: Google recommends checking the uniqueness of message IDs so a redelivery does not make a second API call.

## Example

```javascript
// A Pub/Sub push body: the notification is base64 JSON in message.data.
const body = { message: { messageId: "136969346945", data: Buffer.from(JSON.stringify({"version":"1.0","packageName":"com.example.app","eventTimeMillis":"1790800914000","subscriptionNotification":{"version":"1.0","notificationType":1,"purchaseToken":"PURCHASE_TOKEN"}})).toString("base64") } };

function decide(body) {
  const n = JSON.parse(Buffer.from(body.message.data, "base64").toString("utf8"));
  if (!(n.subscriptionNotification?.notificationType === 1)) return "ignore";
  return "restore access, extend to the new expiryTime";
}

console.log(decide(body));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `restore access` (checked 2026-10-03).*

## How FullRevenue handles it

FullRevenue answers every handled message with 2xx and every temporary failure with 5xx so Pub/Sub redelivers it. For subscription types it re-reads the subscription from Google with `purchases.subscriptionsv2.get` and applies that state, and it acknowledges a new purchase if the app has not. A purchase FullRevenue has not seen is applied only when the app's **Track new purchases from server-to-server notifications** setting is on. A new order on a token whose access had ended is Google renewing it, so FullRevenue moves the stored end to now and sends `RENEWAL`, not a new purchase and not `UNCANCELLATION`.

## Related

- [What does the Google Play notification SUBSCRIPTION_ON_HOLD mean?](https://up.vocostar.com/docs/notifications/google-subscription-on-hold.md)
- [What does the Google Play notification SUBSCRIPTION_PAUSED mean?](https://up.vocostar.com/docs/notifications/google-subscription-paused.md)
- [What does the Google Play notification SUBSCRIPTION_RENEWED mean?](https://up.vocostar.com/docs/notifications/google-subscription-renewed.md)
- [Which webhook events does FullRevenue send?](https://up.vocostar.com/docs/api/webhook-events.md)
- [Set up Google Play notifications in FullRevenue](https://up.vocostar.com/docs/guides/google-play.md)

## Source

- [Google: Real-time developer notifications reference guide](https://developer.android.com/google/play/billing/rtdn-reference)
- [Google: Subscription lifecycle](https://developer.android.com/google/play/billing/lifecycle/subscriptions)
- [FullRevenue server: stores/google/notifications.ts (how the message is received)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/google/notifications.ts)
- [FullRevenue server: stores/google/sync.ts (how the purchase is re-read and applied)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/google/sync.ts)
- [FullRevenue server: stores/google/map.ts (how Google's state becomes a stored purchase)](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/google/map.ts)
- [FullRevenue core: events.ts (how a change becomes a webhook event)](https://github.com/fullappio/fullrevenue/blob/main/packages/core/src/events.ts)

Checked: 2026-10-03
