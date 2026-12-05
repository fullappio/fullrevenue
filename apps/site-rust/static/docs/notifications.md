---
title: "What do App Store and Google Play server notifications mean?"
description: "One page per Apple App Store Server Notifications v2 type and subtype and per Google Play real-time developer notification type: what triggers it, what your server should do, and how FullRevenue handles it."
url: https://up.vocostar.com/docs/notifications
---

# What do App Store and Google Play server notifications mean?

Each page below answers one store notification in a sentence, then gives what triggers it, what your server should do, an example you can run and how FullRevenue applies it (38 pages). The events FullRevenue then sends to your own webhook are in [which webhook events FullRevenue sends](https://up.vocostar.com/docs/api/webhook-events.md).

## Apple App Store Server Notifications v2

The `notificationType` and `subtype` values in the signed payload that the App Store posts to your server.

- [What does the App Store notification SUBSCRIBED mean?](https://up.vocostar.com/docs/notifications/apple-subscribed.md)
- [What does the App Store notification DID_RENEW mean?](https://up.vocostar.com/docs/notifications/apple-did-renew.md)
- [What does the App Store notification DID_RENEW with subtype BILLING_RECOVERY mean?](https://up.vocostar.com/docs/notifications/apple-did-renew-billing-recovery.md)
- [What does the App Store notification DID_FAIL_TO_RENEW mean?](https://up.vocostar.com/docs/notifications/apple-did-fail-to-renew.md)
- [What does the App Store notification GRACE_PERIOD_EXPIRED mean?](https://up.vocostar.com/docs/notifications/apple-grace-period-expired.md)
- [What does the App Store notification DID_CHANGE_RENEWAL_STATUS mean?](https://up.vocostar.com/docs/notifications/apple-did-change-renewal-status.md)
- [What does the App Store notification DID_CHANGE_RENEWAL_STATUS with subtype AUTO_RENEW_DISABLED mean?](https://up.vocostar.com/docs/notifications/apple-did-change-renewal-status-auto-renew-disabled.md)
- [What does the App Store notification DID_CHANGE_RENEWAL_PREF mean?](https://up.vocostar.com/docs/notifications/apple-did-change-renewal-pref.md)
- [What does the App Store notification EXPIRED mean?](https://up.vocostar.com/docs/notifications/apple-expired.md)
- [What does the App Store notification EXPIRED with subtype VOLUNTARY mean?](https://up.vocostar.com/docs/notifications/apple-expired-voluntary.md)
- [What does the App Store notification EXPIRED with subtype BILLING_RETRY mean?](https://up.vocostar.com/docs/notifications/apple-expired-billing-retry.md)
- [What does the App Store notification OFFER_REDEEMED mean?](https://up.vocostar.com/docs/notifications/apple-offer-redeemed.md)
- [What does the App Store notification ONE_TIME_CHARGE mean?](https://up.vocostar.com/docs/notifications/apple-one-time-charge.md)
- [What does the App Store notification PRICE_INCREASE mean?](https://up.vocostar.com/docs/notifications/apple-price-increase.md)
- [What does the App Store notification REFUND mean?](https://up.vocostar.com/docs/notifications/apple-refund.md)
- [What does the App Store notification REFUND_REVERSED mean?](https://up.vocostar.com/docs/notifications/apple-refund-reversed.md)
- [What does the App Store notification REFUND_DECLINED mean?](https://up.vocostar.com/docs/notifications/apple-refund-declined.md)
- [What does the App Store notification REVOKE mean?](https://up.vocostar.com/docs/notifications/apple-revoke.md)
- [What does the App Store notification RENEWAL_EXTENDED mean?](https://up.vocostar.com/docs/notifications/apple-renewal-extended.md)
- [What does the App Store notification RENEWAL_EXTENSION mean?](https://up.vocostar.com/docs/notifications/apple-renewal-extension.md)
- [What does the App Store notification CONSUMPTION_REQUEST mean?](https://up.vocostar.com/docs/notifications/apple-consumption-request.md)
- [What does the App Store notification TEST mean?](https://up.vocostar.com/docs/notifications/apple-test.md)

## Google Play real-time developer notifications

The notification types in the Pub/Sub message that Google Play publishes for subscriptions, one-time products and voided purchases.

- [What does the Google Play notification SUBSCRIPTION_PURCHASED mean?](https://up.vocostar.com/docs/notifications/google-subscription-purchased.md)
- [What does the Google Play notification SUBSCRIPTION_RENEWED mean?](https://up.vocostar.com/docs/notifications/google-subscription-renewed.md)
- [What does the Google Play notification SUBSCRIPTION_CANCELED mean?](https://up.vocostar.com/docs/notifications/google-subscription-canceled.md)
- [What does the Google Play notification SUBSCRIPTION_ON_HOLD mean?](https://up.vocostar.com/docs/notifications/google-subscription-on-hold.md)
- [What does the Google Play notification SUBSCRIPTION_IN_GRACE_PERIOD mean?](https://up.vocostar.com/docs/notifications/google-subscription-in-grace-period.md)
- [What does the Google Play notification SUBSCRIPTION_RESTARTED mean?](https://up.vocostar.com/docs/notifications/google-subscription-restarted.md)
- [What does the Google Play notification SUBSCRIPTION_RECOVERED mean?](https://up.vocostar.com/docs/notifications/google-subscription-recovered.md)
- [What does the Google Play notification SUBSCRIPTION_DEFERRED mean?](https://up.vocostar.com/docs/notifications/google-subscription-deferred.md)
- [What does the Google Play notification SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED mean?](https://up.vocostar.com/docs/notifications/google-subscription-pause-schedule-changed.md)
- [What does the Google Play notification SUBSCRIPTION_PAUSED mean?](https://up.vocostar.com/docs/notifications/google-subscription-paused.md)
- [What does the Google Play notification SUBSCRIPTION_REVOKED mean?](https://up.vocostar.com/docs/notifications/google-subscription-revoked.md)
- [What does the Google Play notification SUBSCRIPTION_EXPIRED mean?](https://up.vocostar.com/docs/notifications/google-subscription-expired.md)
- [What does the Google Play notification SUBSCRIPTION_PENDING_PURCHASE_CANCELED mean?](https://up.vocostar.com/docs/notifications/google-subscription-pending-purchase-canceled.md)
- [What does the Google Play notification ONE_TIME_PRODUCT_PURCHASED mean?](https://up.vocostar.com/docs/notifications/google-one-time-product-purchased.md)
- [What does the Google Play notification ONE_TIME_PRODUCT_CANCELED mean?](https://up.vocostar.com/docs/notifications/google-one-time-product-canceled.md)
- [What does the Google Play notification VOIDED_PURCHASE mean?](https://up.vocostar.com/docs/notifications/google-voided-purchase.md)
