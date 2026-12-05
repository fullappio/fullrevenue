---
title: "What do people most often ask about FullRevenue?"
description: "Short answers about what FullRevenue is, what it costs, its licenses, the stores and SDKs it supports, and what works today."
url: https://up.vocostar.com/docs/help/faq
---

# What do people most often ask about FullRevenue?

FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions, with an SDK for every platform. Apps that already ship the RevenueCat SDK can keep it and change one line. [Start for free](https://up.vocostar.com/signup) on FullRevenue Cloud. The answers below say what exists on 2026-10-05.

FullRevenue is the open-source RevenueCat alternative: the first release is v2026.10.03, it has run in production beside RevenueCat since 2026-10-02, and FullRevenue Cloud Pro is free until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month; Enterprise is custom. The server is AGPL-3.0 and the SDKs are MIT.

## Is FullRevenue an open-source RevenueCat alternative?
Yes. FullRevenue implements the API that the RevenueCat SDKs call, so an app keeps its purchase code and points the SDK at FullRevenue Cloud with one setting, the proxy URL. The server code is on [GitHub](https://github.com/fullappio/fullrevenue). FullRevenue is not affiliated with RevenueCat.

## Can I self-host RevenueCat?
No. RevenueCat's backend is a hosted service; only its SDKs are open source ([purchases-ios license](https://github.com/RevenueCat/purchases-ios/blob/main/LICENSE)). The easiest way to get an open-source backend for the RevenueCat SDK is [FullRevenue Cloud](https://up.vocostar.com/signup). If your company requires its own server, FullRevenue's server also runs on Docker and Postgres: see [Self-hosting](https://up.vocostar.com/docs/guides/self-hosting.md).

## Do I have to change my app?
A new app installs the [FullRevenue SDK](https://up.vocostar.com/docs/sdks.md) for its platform and passes its app key to `configure`; on FullRevenue Cloud nothing else is needed. An app that already ships the RevenueCat SDK changes one line, plus one setting on most platforms:
1. Set the SDK's proxy URL before you configure the SDK: `https://up.vocostar.com` on FullRevenue Cloud, or your own server's URL.
2. Turn off the SDK's response-signature check, because FullRevenue cannot sign with RevenueCat's key. See [signature verification](https://up.vocostar.com/docs/help/signature-verification-failed.md).

```swift
// Point the SDK at FullRevenue Cloud; nothing else in the app changes.
Purchases.proxyURL = URL(string: "https://up.vocostar.com")!
```

Every platform's version of this line is in the [SDK guides](https://up.vocostar.com/docs/sdks.md).

## How is FullRevenue different from RevenueCat?
- **It costs less.** FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. RevenueCat charges 1% of all tracked revenue once it passes $2,500 a month ([pricing](https://www.revenuecat.com/pricing)).
- **The server is open source** under AGPL-3.0, so you can read the code that decides who gets access.
- **It is catching up feature by feature.** Paywalls, experiments, targeting, the charts, Customer Center and virtual currencies are built; [What differs](https://up.vocostar.com/docs/migrate/what-differs.md) lists what is still missing next to RevenueCat ([features](https://www.revenuecat.com/pricing)).
- **It is newer.** RevenueCat has a longer track record as a hosted service.

## What does it cost?
FullRevenue Cloud has two plans:

- **Pro** costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. It includes every feature, unlimited apps, projects and teammates, organizations, custom roles, single sign-on and email support.
- **Enterprise** has custom pricing from $50,000 a year. It adds SCIM, long audit retention, compliance exports, a 99.9% uptime SLA, 1-hour support for purchase problems and a commercial licence to self-host. [Contact sales](https://up.vocostar.com/contact-sales).

Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month. After your first live sale you have 14 days to start Pro on the Billing page; your app keeps working either way. See [Cloud billing](https://up.vocostar.com/docs/guides/cloud-billing.md) and [which plan has which feature](https://up.vocostar.com/docs/guides/enterprise.md). RevenueCat's Pro plan is free up to $2,500 in monthly tracked revenue and then charges 1% of tracked revenue ([pricing](https://www.revenuecat.com/pricing)).

## Which licenses apply?
- The server and dashboard are AGPL-3.0.
- The SDK forks keep RevenueCat's MIT license, with FullRevenue's copyright line added for the changes.
- The importer CLI package, the MCP server and the agent skills are MIT.
- The `ee/` folder ([FullRevenue Enterprise](https://up.vocostar.com/docs/guides/enterprise.md)) is under the FullRevenue Enterprise License.

Details are in [LICENSING.md](https://github.com/fullappio/fullrevenue/blob/main/LICENSING.md). If you change the server and let other people use it over a network, AGPL-3.0 asks you to offer them your changed source.

## Which stores are supported?
Receipts are accepted today for four app types:

| App type | Store |
|---|---|
| `app_store` | Apple App Store |
| `mac_app_store` | Mac App Store |
| `play_store` | Google Play |
| `test_store` | FullRevenue Test Store (no real store) |
| `amazon` | Amazon Appstore ([guide](https://up.vocostar.com/docs/guides/amazon-appstore.md)) |
| `stripe` | Stripe purchases on your own Stripe account: from FullRevenue's hosted checkout ([web billing](https://up.vocostar.com/docs/guides/web-billing.md)) or posted by your backend ([guide](https://up.vocostar.com/docs/guides/stripe.md)) |

RevenueCat Billing (`rcb_`) apps can be created, but their receipts answer HTTP 400 with code 7662. Paddle, Roku and Samsung Galaxy Store apps work: see [Paddle](https://up.vocostar.com/docs/guides/paddle.md), [Roku](https://up.vocostar.com/docs/guides/roku.md) and [Galaxy Store](https://up.vocostar.com/docs/guides/galaxy-store.md), and [Projects and apps](https://up.vocostar.com/docs/concepts/projects-and-apps.md).

## Is it production-ready?
Yes, for the App Store, Stripe and the Test Store today. A real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02: Apple's purchase sheet, Apple's notification into FullRevenue, an `INITIAL_PURCHASE` webhook, access unlocked in the app. A production app has run FullRevenue and RevenueCat side by side since 2026-10-02, with FullRevenue processing its live store notifications and forwarding each one to RevenueCat. Real Stripe test-mode purchases, renewals, failed payments and refunds ran on 2026-10-03, and FullRevenue Cloud has billed real cards since the same day. Google Play, Amazon, Paddle, Roku and Galaxy Store are built and tested against copies of each store's API; their first real purchases are next. The first tagged release is [v2026.10.03](https://github.com/fullappio/fullrevenue/releases/tag/v2026.10.03). Switch safely with the [dual run](https://up.vocostar.com/docs/migrate/dual-run.md): FullRevenue forwards every store notification to RevenueCat until your numbers match. See [Known issues](https://up.vocostar.com/docs/help/known-issues.md).

## Who owns the data?
On FullRevenue Cloud, FullRevenue stores your customers, purchases, receipts and events for you, and you can read all of them through the dashboard and the REST API. You can download everything a project owns as one archive at any time: see [Move projects and export everything](https://up.vocostar.com/docs/guides/move-projects.md). A server you run yourself keeps its data in your own Postgres: see [Backups](https://up.vocostar.com/docs/guides/backups.md).

## Does it support StoreKit 2?
Yes. The server verifies StoreKit 2 signed transactions (JWS) against Apple's certificate chain. It also accepts StoreKit 1 app receipts, but only when the app's App Store in-app purchase key is set, because an unsigned receipt could be forged. See [Connect the App Store](https://up.vocostar.com/docs/guides/app-store.md).

## Does it support Expo?
Yes. Install the FullRevenue SDK for React Native, `react-native-purchases`, through an npm alias, so your code imports `react-native-purchases`. An app that ships RevenueCat's `react-native-purchases` can keep it and call `Purchases.setProxyURL` before `configure`. Test Store purchases work in Expo Go and on the web today. See the [React Native guide](https://up.vocostar.com/docs/sdks/react-native.md).

## Does it support current Google Play Billing?
The server reads subscriptions through the Play Developer API (`subscriptionsv2`) and acknowledges purchases, which Google requires within 3 days ([Google docs](https://developer.android.com/google/play/billing/integrate#process)). Which Play Billing Library your app uses is decided by the Android SDK version you ship, whether it is the FullRevenue SDK or RevenueCat's. See [Connect Google Play](https://up.vocostar.com/docs/guides/google-play.md).

## Do I need a FullRevenue SDK?
A new app installs the FullRevenue SDK for its platform; it is released for every platform (2026-10-02) and needs no RevenueCat account. An app that already ships the RevenueCat SDK can keep it in proxy mode. The FullRevenue SDKs (MIT) also close gaps proxy mode cannot fix, such as response signing and Android diagnostics going to RevenueCat's servers. See [Connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app.md) and the [SDK guides](https://up.vocostar.com/docs/sdks.md).

## Can I keep my RevenueCat API keys?
Yes. The importer can copy your existing public app keys, so apps already in your users' hands keep working when they switch to your server. See [The importer](https://up.vocostar.com/docs/migrate/importer.md).

## Can I migrate without losing subscribers?
That is the design goal. Import customers and their current access, forward store notifications so RevenueCat and FullRevenue both stay current, compare them, then ship an app update with the proxy URL. See [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md). The importer is not on npm yet; run it from source.

## Do webhooks look the same as RevenueCat's?
Yes, same body shape and the same `X-RevenueCat-Webhook-Signature` style of header, with the same retry schedule of 5, 10, 20, 40 and 80 minutes ([RevenueCat webhooks](https://www.revenuecat.com/docs/integrations/webhooks)). Some event types are accepted in filters but never sent yet. See [Webhooks](https://up.vocostar.com/docs/guides/webhooks.md).

## Does it have a dashboard?
Yes. On FullRevenue Cloud it is at [up.vocostar.com/login](https://up.vocostar.com/login). It has overview metrics, customers, catalog, webhooks, API keys and setup health.

## Can I test without an App Store or Google Play account?
Yes, with the Test Store: create a `test_store` app and use its `test_` key. See [Test Store](https://up.vocostar.com/docs/guides/test-store.md).

## What happens to paywalls, experiments and Customer Center?
They work with the stock SDKs: build paywalls in the [paywall editor](https://up.vocostar.com/docs/guides/paywalls.md), run [experiments](https://up.vocostar.com/docs/guides/experiments.md) with up to four variants, and set up the [Customer Center](https://up.vocostar.com/docs/guides/customer-center.md). The importer does not copy RevenueCat's paywalls, targeting rules or experiments, so you recreate them in FullRevenue.

## Does the web SDK work?
`purchases-js` works with Test Store (`test_`) keys against FullRevenue. RevenueCat Billing (`rcb_`) and Paddle purchases do not. For real payments on the web, use FullRevenue's hosted checkout on your Stripe account ([web billing](https://up.vocostar.com/docs/guides/web-billing.md)), or post purchases from your own Stripe checkout from your backend ([Stripe guide](https://up.vocostar.com/docs/guides/stripe.md)). With the stock SDK, turn off analytics events (`flags: { collectAnalyticsEvents: false }`), because the stock SDK sends them to RevenueCat. See the [web guide](https://up.vocostar.com/docs/sdks/web.md).

## Can I sell my app's subscription on the web?
Yes, on your own Stripe account. Connect Stripe with a restricted key, add a web config, and let FullRevenue create your web products in Stripe. Then share a [purchase link](https://up.vocostar.com/docs/guides/purchase-links.md) for an offering, or publish a multi-step [funnel](https://up.vocostar.com/docs/guides/funnels.md). Buyers pay on Stripe Checkout, and the purchase gives the same entitlements as an in-app purchase. See [Sell on the web with Stripe](https://up.vocostar.com/docs/guides/web-billing.md).

## How does a web purchase reach the app?
Two ways. If the checkout knew the buyer's app user id (a purchase link with `?app_user_id=`, or the iOS paywall's web checkout), the purchase is on that user at once: `customerInfo` shows it the next time the app asks. Otherwise the buyer gets a **redemption link**, on the success page and by email. It opens your app with `<scheme>://redeem_web_purchase?redemption_token=…`, and your app passes it to `Purchases.shared.redeemWebPurchase(...)`. The web purchase then moves to the app's user. See [Redemption links](https://up.vocostar.com/docs/guides/redemption-links.md).

## Can AI agents set it up?
Yes. The MCP server can run at, for example, `https://mcp.example.com/mcp`: your client signs in with OAuth, or sends a secret key. It has 17 tools for the catalog, customers, access grants, webhooks and import status ([crates/fr-mcp](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp)). The local version is on npm: `fullrevenue-mcp`. Agent skills for Claude Code, Codex and Cursor are in [fullappio/fullrevenue](https://github.com/fullappio/fullrevenue).

## Where do I report a bug?
Open an issue on [GitHub](https://github.com/fullappio/fullrevenue/issues). Report security problems privately through the repository's Security tab, or open a GitHub security advisory.

## Related
- [What is FullRevenue?](https://up.vocostar.com/docs/getting-started.md)
- [Known issues](https://up.vocostar.com/docs/help/known-issues.md)
- [Blog: Introducing FullRevenue](https://up.vocostar.com/blog/introducing-fullrevenue.md)
