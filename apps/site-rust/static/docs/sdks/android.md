---
title: "How do I add in-app purchases to an Android app with FullRevenue?"
description: "Add com.revenuecat.purchases:purchases from Maven Central and call Purchases.configure with your app's key in Application.onCreate(). On FullRevenue Cloud nothing else is needed, and diagnostics and events go to FullRevenue too."
url: https://up.vocostar.com/docs/sdks/android
---

# How do I add in-app purchases to an Android app with FullRevenue?

> **FullRevenue today:** FullRevenue publishes no build of this SDK. Install the stock RevenueCat SDK, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) before `configure`, and leave entitlement verification `disabled`. Where this page names a FullRevenue fork, release or default host, it describes the former RevenueDot builds. Only Flutter has a FullRevenue SDK ([Flutter](/docs/sdks/flutter)).

Add the FullRevenue SDK, `com.revenuecat.purchases:purchases`, from Maven Central, then call `Purchases.configure` in `Application.onCreate()` with your app's key from FullRevenue. On FullRevenue Cloud nothing else is needed. Purchases, customer info, offerings, diagnostics, paywall events and ad events all go to FullRevenue.

## Install the FullRevenue SDK and pass your key
**It is on Maven Central** under the group `com.revenuecat.purchases`, with upstream's artifact ids and version numbers (10.23.3 is the newest; 10.23.0 and 10.22.1 are there for the wrappers that pin them). The source is [github.com/RevenueCat/purchases-android](https://github.com/RevenueCat/purchases-android).
```kotlin
// build.gradle.kts
implementation("com.revenuecat.purchases:purchases:10.23.3")
implementation("com.revenuecat.purchases:purchases-ui:10.23.3") // only for paywalls
```
```kotlin
import com.revenuecat.purchases.Purchases
import com.revenuecat.purchases.PurchasesConfiguration

class MainApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        Purchases.configure(PurchasesConfiguration.Builder(this, "goog_...").build())
    }
}
```
- The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `com.revenuecat.purchases.*` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account.
- Use the app's `goog_...` key from FullRevenue, or `test_...` for the Test Store. See [Which key goes where](https://up.vocostar.com/docs/concepts/projects-and-apps.md#which-key-goes-where).
- **On FullRevenue Cloud** the SDK already calls `https://up.vocostar.com`, so there is nothing else to set. It trusts FullRevenue Cloud's response-signing key.

**Self-hosting:** set `Purchases.proxyURL` to your server **before** `configure`, and set `EntitlementVerificationMode.DISABLED`. Your server signs with its own key, which this build does not trust. Diagnostics, paywall events and ad events follow the proxy URL to your server.
```kotlin
import com.revenuecat.purchases.EntitlementVerificationMode
import java.net.URL

Purchases.proxyURL = URL("https://fullrevenue.example.com")
Purchases.configure(
    PurchasesConfiguration.Builder(this, "goog_...")
        // A self-hosted server signs with its own key. The default, INFORMATIONAL, would log every response as a failed check, so set DISABLED unless you build the SDK with your key.
        .entitlementVerificationMode(EntitlementVerificationMode.DISABLED)
        .build()
)
```
- The Android emulator reaches your computer at `http://10.0.2.2:8787`. Plain `http` also needs a network security config that allows cleartext traffic to that host.
- To get verified responses from your own server, build the SDK with your public key. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).

## Check an entitlement and make a purchase
Check the entitlement your app unlocks, here `pro`, then buy a package from the current offering, the set of products your paywall shows. These are the coroutine helpers.
```kotlin
val customerInfo = Purchases.sharedInstance.awaitCustomerInfo()
val isPro = customerInfo.entitlements["pro"]?.isActive == true

val offerings = Purchases.sharedInstance.awaitOfferings()
val pkg = offerings.current?.availablePackages?.firstOrNull() ?: return
try {
    val result = Purchases.sharedInstance.awaitPurchase(PurchaseParams.Builder(activity, pkg).build())
    val nowPro = result.customerInfo.entitlements["pro"]?.isActive == true
} catch (e: PurchasesTransactionException) {
    if (e.userCancelled) return
}
```
The purchase goes to `POST /v1/receipts` with the Google Play purchase token. FullRevenue verifies it with Google, which needs the app's service account. See [Connect Google Play](https://up.vocostar.com/docs/guides/google-play.md).

## Web purchases: redemption links
Customers who buy on the web through a FullRevenue [purchase link](https://up.vocostar.com/docs/guides/purchase-links.md) or [funnel](https://up.vocostar.com/docs/guides/funnels.md) unlock the app with a redemption link, `<scheme>://redeem_web_purchase?redemption_token=…`. Add an intent filter for the scheme to your activity, then pass the intent to the SDK:

```kotlin
val redemption = intent.asWebPurchaseRedemption() ?: return
Purchases.sharedInstance.redeemWebPurchase(redemption) { result ->
    when (result) {
        is RedeemWebPurchaseListener.Result.Success -> Unit // The entitlement is active.
        is RedeemWebPurchaseListener.Result.Expired -> showMessage("Expired. A new link went to ${result.obfuscatedEmail}.")
        else -> showMessage("Could not redeem.")
    }
}
```

Call it from `onCreate` and `onNewIntent`. Full setup: [Redemption links](https://up.vocostar.com/docs/guides/redemption-links.md) and [Sell on the web with Stripe](https://up.vocostar.com/docs/guides/web-billing.md).

## Test Store
Create a `test_store` app in FullRevenue and pass its `test_...` key to `configure`. The SDK shows a Test Store dialog instead of Google Play's purchase sheet.
- **Test Store keys only work in debug builds.** In a release build the SDK shows an error screen and stops the app on purpose. Ship with the `goog_` key.
- Test Store prices come from each product's Test Store price. Set it in the dashboard (Product catalog, Edit product) or with `test_store_price` on `POST /v2/projects/{project_id}/products`; a product without one shows 0.
- For Google Play test tracks and license testers, see [Sandbox testing](https://up.vocostar.com/docs/guides/sandbox-testing.md).

More: [Test Store](https://up.vocostar.com/docs/guides/test-store.md).

## Switching from RevenueCat? Keep your SDK and change one line
An app that ships RevenueCat's Android SDK can keep it. Set `Purchases.proxyURL` to FullRevenue before `Purchases.configure` (`https://up.vocostar.com` on FullRevenue Cloud, or your own server), and set `EntitlementVerificationMode.DISABLED`. Purchases, customer info and offerings then go to FullRevenue. **RevenueCat's Android SDK still sends diagnostics, paywall events and ad events to RevenueCat's hosts**, even with a proxy URL; the FullRevenue SDK sends them to FullRevenue.

```kotlin
import com.revenuecat.purchases.EntitlementVerificationMode
import com.revenuecat.purchases.Purchases
import com.revenuecat.purchases.PurchasesConfiguration
import java.net.URL

class MainApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        // Point the SDK at your FullRevenue server; nothing else in the app changes.
        Purchases.proxyURL = URL("https://fullrevenue.example.com")
        Purchases.configure(
            PurchasesConfiguration.Builder(this, "goog_...")
                // The default (INFORMATIONAL) logs every FullRevenue response as a failed signature check.
                .entitlementVerificationMode(EntitlementVerificationMode.DISABLED)
                .build()
        )
    }
}
```
- Set `proxyURL` **before** `configure`.
- Use the app's `goog_...` key from FullRevenue, or your old RevenueCat key if the [importer](https://up.vocostar.com/docs/migrate/importer.md) kept it.
- **Turn entitlement verification off.** RevenueCat's SDK checks signatures with RevenueCat's key, so FullRevenue responses read as failed. The default, `INFORMATIONAL`, logs the failure and still grants access. Set `DISABLED`. **Never use `ENFORCED` with RevenueCat's SDK**: every request would fail. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).
- **Or install the FullRevenue SDK in the same release.** Kotlin packages stay `com.revenuecat.purchases.*`, so imports do not change. See [Install the FullRevenue SDK](#install-the-fullrevenue-sdk-and-pass-your-key).

**Call `syncPurchases()` once** on the first launch of the update. It sends the device's Google Play purchases, with their purchase tokens, to FullRevenue. That is also how FullRevenue gets any purchase token the importer could not find.
```kotlin
// Once, after this update: send purchases made while the app talked to RevenueCat.
Purchases.sharedInstance.syncPurchases()
```

The whole app change fits in one diff:
```diff
 override fun onCreate() {
     super.onCreate()
+    // Point the SDK at your FullRevenue server; nothing else in the app changes. Must be set before configure.
+    Purchases.proxyURL = URL("https://fullrevenue.example.com")
     Purchases.configure(
         PurchasesConfiguration.Builder(this, "goog_...")
+            // The default (INFORMATIONAL) logs every FullRevenue response as failed signature verification.
+            .entitlementVerificationMode(EntitlementVerificationMode.DISABLED)
             .build()
     )
+    // Once, after this update: send purchases made while the app talked to RevenueCat.
+    Purchases.sharedInstance.syncPurchases()
 }
```
The full order of steps is in [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).

## Examples
- [mobile/android-compose](https://github.com/fullappio/fullrevenue): a Jetpack Compose paywall app. It is written but has not been compiled yet.

## Related
- [All SDKs](https://up.vocostar.com/docs/sdks.md)
- [Connect Google Play](https://up.vocostar.com/docs/guides/google-play.md)
- [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md)
- [Redemption links](https://up.vocostar.com/docs/guides/redemption-links.md)
- [What differs from RevenueCat](https://up.vocostar.com/docs/migrate/what-differs.md)
