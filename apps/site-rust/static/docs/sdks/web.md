---
title: "How do I add FullRevenue to a web app with purchases-js?"
description: "Install @revenuecat/purchases-js and call Purchases.configure with a Test Store key and your user's ID. It buys with Test Store (test_) keys; to take real payments on the web, send buyers to a FullRevenue purchase link or funnel on your Stripe account."
url: https://up.vocostar.com/docs/sdks/web
---

# How do I add FullRevenue to a web app with purchases-js?

> **FullRevenue today:** FullRevenue publishes no build of this SDK. Install the stock RevenueCat SDK, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) before `configure`, and leave entitlement verification `disabled`. Where this page names a FullRevenue fork, release or default host, it describes the former RevenueDot builds. Only Flutter has a FullRevenue SDK ([Flutter](/docs/sdks/flutter)).

Install `@revenuecat/purchases-js`, the FullRevenue SDK for the web, and call `Purchases.configure` with a Test Store (`test_`) key and your user's ID. On FullRevenue Cloud nothing else is needed. **purchases-js buys only with Test Store keys today.** To take real payments on the web, send buyers to a FullRevenue [purchase link](https://up.vocostar.com/docs/guides/purchase-links.md) or [funnel](https://up.vocostar.com/docs/guides/funnels.md), which run Stripe Checkout on your own Stripe account ([web billing](https://up.vocostar.com/docs/guides/web-billing.md)). Purchases from your own Stripe checkout are posted by your backend with the Stripe app's `strp_` key ([Stripe guide](https://up.vocostar.com/docs/guides/stripe.md)).

## Install the FullRevenue SDK and pass your key
**Version 1.67.0 is on npm** as `@revenuecat/purchases-js`. The source is [github.com/RevenueCat/purchases-js](https://github.com/RevenueCat/purchases-js).
```bash
npm install @revenuecat/purchases-js@1.67.0
```
```ts
import { Purchases } from "@revenuecat/purchases-js";

const purchases = Purchases.configure({
  apiKey: "test_...",
  appUserId: "user_123",
});
```
- The FullRevenue SDK for the web is built from RevenueCat's open-source purchases-js (MIT license), so your code calls `Purchases` the same way. It sends every request, including analytics events, to FullRevenue and needs no RevenueCat account. Its checkout reads "Secure checkout by FullRevenue".
- **On FullRevenue Cloud** the SDK already calls `https://up.vocostar.com`, so there is nothing else to set.
- purchases-js needs an `appUserId`. Pass your signed-in user's id, or one from `Purchases.generateRevenueCatAnonymousAppUserId()`. See [Anonymous app user IDs](https://up.vocostar.com/docs/concepts/customers-and-app-user-ids.md#anonymous-app-user-ids).
- purchases-js does not check response signatures, so there is no verification setting. The server still signs `/v1` and `/rcbilling` responses when `FULLREVENUE_SIGNING_KEY` is set, for the native SDKs. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).

**Self-hosting:** pass your server's address as `httpConfig.proxyURL`. Your FullRevenue server allows browser calls to `/v1` and `/rcbilling` from any origin.
```ts
const purchases = Purchases.configure({
  apiKey: "test_...",
  appUserId: "user_123",
  // Your server's address. No trailing slash: the SDK rejects a proxy URL that ends with "/".
  httpConfig: { proxyURL: "https://fullrevenue.example.com" },
});
```

## Check an entitlement and make a purchase
Check the entitlement your app unlocks, here `pro`, then buy a package from the current offering, the set of products your paywall shows.
```ts
const customerInfo = await purchases.getCustomerInfo();
const isPro = "pro" in customerInfo.entitlements.active;

const offerings = await purchases.getOfferings();
const rcPackage = offerings.current?.availablePackages[0];
if (rcPackage) {
  const { customerInfo: after } = await purchases.purchase({ rcPackage });
  const nowPro = "pro" in after.entitlements.active;
}
```
With a `test_` key, `purchase` opens the Test Store modal instead of a payment form.

## Which web purchases work
- **Test Store** inside purchases-js: create a `test_store` app in FullRevenue and use its `test_...` key. See [Test Store](https://up.vocostar.com/docs/guides/test-store.md).
- Test Store purchases are always sandbox purchases.
- Test Store prices come from each product's Test Store price. Set it in the dashboard (Product catalog, Edit product) or with `test_store_price` on `POST /v2/projects/{project_id}/products`; a product without one shows 0.
- **Real payments** go through FullRevenue's hosted checkout on your Stripe account, not through purchases-js. Link to a purchase link with `?app_user_id=` set to the same app user id you pass to `Purchases.configure`; after payment, `getCustomerInfo()` shows the entitlement, because entitlements belong to the customer, not to one app. See [Sell on the web with Stripe](https://up.vocostar.com/docs/guides/web-billing.md).
- RevenueCat Billing (`rcb_`) and Paddle (`pdl_`) apps can be created, but FullRevenue does not accept their purchases: it answers their receipts with error 7662, and purchases-js's own Web Billing checkout answers an error. See [What differs from RevenueCat](https://up.vocostar.com/docs/migrate/what-differs.md).

## Switching from RevenueCat? Keep your SDK and change one line
An app that ships RevenueCat's `@revenuecat/purchases-js` can keep it. Pass `httpConfig: { proxyURL: "https://fullrevenue.example.com" }` to `Purchases.configure` (`https://up.vocostar.com` on FullRevenue Cloud), and set `flags: { collectAnalyticsEvents: false }` so RevenueCat's SDK does not send analytics events to RevenueCat.

```ts
import { Purchases } from "@revenuecat/purchases-js";

const purchases = Purchases.configure({
  apiKey: "test_...",
  appUserId: "user_123",
  // Point the SDK at your FullRevenue server; nothing else in the app changes. No trailing slash.
  httpConfig: { proxyURL: "https://fullrevenue.example.com" },
  // RevenueCat's SDK sends analytics events to RevenueCat even with a proxy URL; turn them off.
  flags: { collectAnalyticsEvents: false },
});
```
- There is no store history to sync on the web, so no `syncPurchases` step is needed after a migration.
- **Or install the FullRevenue SDK under the same name.** An npm alias keeps every `@revenuecat/purchases-js` import, and you can leave `collectAnalyticsEvents` on:
  ```json
  {
    "dependencies": {
      "@revenuecat/purchases-js": "npm:@revenuecat/purchases-js@1.67.0"
    }
  }
  ```
  The [purchases-js Vite example](https://github.com/fullappio/fullrevenue), installed with this alias from npm, passes its four Playwright tests against a FullRevenue server: a Test Store purchase that unlocks `pro` on the server, sign-in keeping `pro`, a canceled purchase, and the preview plans.

The whole app change fits in one diff:
```diff
 const purchases = Purchases.configure({
   apiKey: "test_...",
   appUserId,
+  // Point the SDK at your FullRevenue server; nothing else in the app changes. No trailing slash.
+  httpConfig: { proxyURL: "https://fullrevenue.example.com" },
+  // Analytics events do not use the proxy URL; turn them off to keep all traffic on your server.
+  flags: { collectAnalyticsEvents: false },
 });
```
If you sell through RevenueCat Web Billing today, keep those subscriptions on RevenueCat: the importer copies their current access, but renewals stay with RevenueCat. New web sales can start on FullRevenue's [hosted checkout](https://up.vocostar.com/docs/guides/web-billing.md). See [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).

## Examples
- [web/purchases-js-vite](https://github.com/fullappio/fullrevenue): a Vite page that configures purchases-js with a proxy URL, buys through the Test Store and shows the entitlement.

## Related
- [All SDKs](https://up.vocostar.com/docs/sdks.md)
- [Test Store](https://up.vocostar.com/docs/guides/test-store.md)
- [Sell on the web with Stripe](https://up.vocostar.com/docs/guides/web-billing.md)
- [Customers and app user IDs](https://up.vocostar.com/docs/concepts/customers-and-app-user-ids.md)
- [What differs from RevenueCat](https://up.vocostar.com/docs/migrate/what-differs.md)
