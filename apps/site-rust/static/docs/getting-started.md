---
title: "What is FullRevenue?"
description: "FullRevenue is an open-source backend for in-app purchases and subscriptions on the App Store, Google Play, Amazon, Stripe and the web. Install the FullRevenue SDK and start for free on FullRevenue Cloud."
url: https://up.vocostar.com/docs/getting-started
---

# What is FullRevenue?

FullRevenue is an open-source backend for in-app purchases and subscriptions on the App Store, Google Play, Amazon, Stripe and the web. You install the FullRevenue SDK in your app. FullRevenue then checks every purchase with the store, keeps each customer's access in sync and tells your backend what happened. The quickest start is **FullRevenue Cloud**: [start for free](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.

```swift
// iOS: install the FullRevenue SDK, then pass your app's key. On FullRevenue Cloud that is all the setup.
import RevenueCat

Purchases.configure(withAPIKey: "appl_...")
```

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account. The install line for every platform is in [Which SDKs does FullRevenue have?](https://up.vocostar.com/docs/sdks.md).

[![Watch the 2½-minute demo of the FullRevenue platform](https://up.vocostar.com/videos/fullrevenue-platform-demo.webp)](https://up.vocostar.com/videos/fullrevenue-platform-demo.mp4)

*Watch the 2:32 walkthrough, or [on YouTube](https://www.youtube.com/watch?v=iZH8eTC5B1c). [Watch page](https://up.vocostar.com/watch/fullrevenue-platform-demo).*

> Every page states what exists today and what is planned. Current limits are listed in [Known issues](https://up.vocostar.com/docs/help/known-issues.md).

## FullRevenue checks purchases, keeps access in sync and runs your paywalls
- **It checks every purchase with the store.** App Store purchases are verified against Apple's signed transactions and the App Store Server API. Google Play purchases are verified with the Google Play Developer API. Nothing is trusted from the device alone.
- **It keeps each customer's access up to date.** It turns store events (renewals, cancellations, billing problems, refunds, pauses) into **entitlements**. An entitlement is the access your app checks, such as `pro`.
- **It serves your paywall's contents.** An **offering** is the set of products your paywall shows, grouped into **packages**. You build [paywalls](https://up.vocostar.com/docs/guides/paywalls.md) from templates in a visual editor and compare them with [experiments](https://up.vocostar.com/docs/guides/experiments.md).
- **It tells your backend what happened.** [Webhooks](https://up.vocostar.com/docs/guides/webhooks.md) carry an HMAC signature, and [integrations](https://up.vocostar.com/docs/guides/integrations.md) send the same events to analytics and marketing tools.
- **It shows your numbers.** [Charts](https://up.vocostar.com/docs/guides/charts.md) cover revenue, subscribers, trials and churn.
- **It sells beyond the app stores.** [Web checkout](https://up.vocostar.com/docs/guides/web-billing.md) runs on your own Stripe account, and in-app currencies let you sell credits.
- **It gives you APIs and a dashboard.** REST APIs (v1 and v2) and a web dashboard manage the catalog, customers, apps, API keys and webhooks.

## FullRevenue is open source, and Cloud Pro is free until your apps make $10,000 a month
| | FullRevenue |
|---|---|
| Source code | Open source: the server and dashboard are AGPL-3.0 ([repository](https://github.com/fullappio/fullrevenue)), and the SDKs are MIT |
| Where it runs | FullRevenue Cloud at `https://up.vocostar.com` |
| Price | FullRevenue Cloud Pro is free until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month; Enterprise is custom. See [Cloud billing](https://up.vocostar.com/docs/guides/cloud-billing.md) |
| App changes | Install the FullRevenue SDK and pass your app's key. |
| Data | FullRevenue runs the database for you |

## Your app talks to FullRevenue, and FullRevenue talks to the stores
```text
 Your app (FullRevenue SDK)
      │  GET /v1/subscribers/{id}, GET .../offerings, POST /v1/receipts
      ▼
 FullRevenue server ◀──── App Store Server Notifications v2, Google Play real-time notifications
      │  Postgres (customers, purchases, events)
      ├──▶ Webhooks to your backend (INITIAL_PURCHASE, RENEWAL, EXPIRATION ...)
      └──▶ Dashboard and REST API (catalog, customers, keys)
```

1. The app asks FullRevenue for offerings and customer info.
2. The user buys through the App Store, Google Play or the built-in **Test Store**. The Test Store lets you buy before you have an App Store or Google Play account.
3. The SDK posts the purchase to `POST /v1/receipts`. FullRevenue verifies it with the store and answers with updated customer info, including active entitlements.
4. Later changes, such as renewals and refunds, arrive as store notifications. FullRevenue updates the customer and sends webhooks.

## Switching from RevenueCat? Keep your SDK and change one line
An app that already ships the RevenueCat SDK can keep it. Set the SDK's proxy URL to FullRevenue before `configure`, turn off its response-signature check, and keep your purchase code. FullRevenue implements the API that the RevenueCat SDKs call, its REST APIs are RevenueCat-compatible, and its webhooks use RevenueCat's payload shape.

```swift
// Switching from RevenueCat: keep the RevenueCat SDK and point it at FullRevenue Cloud, or at your own server.
Purchases.proxyURL = URL(string: "https://up.vocostar.com")!
Purchases.configure(with: Configuration.Builder(withAPIKey: "appl_...").with(entitlementVerificationMode: .disabled).build())
```

The full order of steps, with the importer and a side-by-side run, is in [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).

FullRevenue is not affiliated with, endorsed by or sponsored by RevenueCat, Inc. "RevenueCat" is a trademark of RevenueCat, Inc. and is used here only to describe compatibility.

## Where to go next
- **Try it in 5 minutes:** [create a free FullRevenue Cloud account](https://up.vocostar.com/signup), then follow the [Quickstart](https://up.vocostar.com/docs/getting-started/quickstart.md).
- **Install the SDK for your platform:** [SDK guides](https://up.vocostar.com/docs/sdks.md).
- **Learn the model:** [Concepts](https://up.vocostar.com/docs/concepts.md).
- **Already selling with your own StoreKit or Google Play Billing code?** [Import your products](https://up.vocostar.com/docs/guides/import-products.md) from App Store Connect, Google Play or Stripe, install the FullRevenue SDK, and call `syncPurchases()` once so current subscribers keep access. See [How do I connect my app?](https://up.vocostar.com/docs/getting-started/connect-your-app.md).
- **Switching from RevenueCat? Keep your SDK and change one line:** [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).
- **Run your own server (advanced):** [Self-hosting](https://up.vocostar.com/docs/guides/self-hosting.md) and [Going to production](https://up.vocostar.com/docs/guides/going-to-production.md).
- **Look something up:** [API reference](https://up.vocostar.com/docs/api.md), [Help center](https://up.vocostar.com/docs/help.md), [Blog](https://up.vocostar.com/blog.md).
