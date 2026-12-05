---
title: "What does the Google Play notification SUBSCRIPTION_DEFERRED mean?"
description: "SUBSCRIPTION_DEFERRED (9) means a subscription's billing date was pushed later with the defer API. The customer keeps full access and is not charged during the deferral."
url: https://up.vocostar.com/docs/notifications/google-subscription-deferred
---

# What does the Google Play notification SUBSCRIPTION_DEFERRED mean?

The Google Play notification SUBSCRIPTION_DEFERRED means the billing date of a subscription was moved later, so the customer gets more time without a charge.

## Quick facts

| | |
|---|---|
| Notification | `subscriptionNotification.notificationType` 9, `SUBSCRIPTION_DEFERRED` |
| Where | Google Play real-time developer notifications (Pub/Sub, `DeveloperNotification`) |
| Sent by | Google Play, as a Cloud Pub/Sub push to your endpoint |
| What Google says | A subscription's recurrence time has been extended. |

## What triggers it

- Your backend called `purchases.subscriptionsv2.defer`, for example for a free week as a promotion or a goodwill gesture.
- During the deferral the customer has full access and is not charged. The renewal date is updated.
- For prepaid plans the defer API moves the expiration time.

## What your server should do

1. Do not trust the message for the state. Google says a notification only tells you the purchase state changed; call the Google Play Developer API (`purchases.subscriptionsv2.get`) with the purchase token to get the full state.
2. Store the new `expiryTime` and extend access to it.
3. Record why the deferral was given, so support can explain it.
4. Do not treat it as a payment.
5. Answer 2xx once you have handled the message, and skip a `messageId` you have seen: Google recommends checking the uniqueness of message IDs so a redelivery does not make a second API call.

## Example

```javascript
// A Pub/Sub push body: the notification is base64 JSON in message.data.
const body = { message: { messageId: "136969346945", data: Buffer.from(JSON.stringify({"version":"1.0","packageName":"com.example.app","eventTimeMillis":"1790800914000","subscriptionNotification":{"version":"1.0","notificationType":9,"purchaseToken":"PURCHASE_TOKEN"}})).toString("base64") } };

function decide(body) {
  const n = JSON.parse(Buffer.from(body.message.data, "base64").toString("utf8"));
  if (!(n.subscriptionNotification?.notificationType === 9)) return "ignore";
  return "extend access to the new expiryTime, no payment";
}

console.log(decide(body));
```

*Run-checked: `npm run check:snippets` runs this snippet with Node and compares its output with `no payment` (checked 2026-10-03).*

## How FullRevenue handles it

FullRevenue answers every handled message with 2xx and every temporary failure with 5xx so Pub/Sub redelivers it. For subscription types it re-reads the subscription from Google with `purchases.subscriptionsv2.get` and applies that state, and it acknowledges a new purchase if the app has not. A purchase FullRevenue has not seen is applied only when the app's **Track new purchases from server-to-server notifications** setting is on. The period start is unchanged and the end moves later, so FullRevenue sends `SUBSCRIPTION_EXTENDED`. No money moves on it: its `price` is 0.

## Related

- [What does the Google Play notification SUBSCRIPTION_RENEWED mean?](https://up.vocostar.com/docs/notifications/google-subscription-renewed.md)
- [What does the Google Play notification SUBSCRIPTION_PAUSED mean?](https://up.vocostar.com/docs/notifications/google-subscription-paused.md)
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

Checked: 2026-10-03
