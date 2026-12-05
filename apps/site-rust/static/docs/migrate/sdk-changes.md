---
title: "What do I change in my app's SDK code to move to FullRevenue?"
description: "In proxy mode, set the proxy URL before configure, turn off signature checks and sync purchases once. With a fork, swap the package and keep your code. Diffs for all ten SDKs."
url: https://up.vocostar.com/docs/migrate/sdk-changes
---

# What do I change in my app's SDK code to move to FullRevenue?

In **proxy mode** you add a few lines: set the proxy URL before `configure`, turn off signature checks, and call `syncPurchases()` once after the update. With a **fork**, you swap the package in your manifest and keep every line of code. Both work today: the FullRevenue SDK forks for all ten SDKs are published on CocoaPods, Swift Package Manager, Maven Central, npm, OpenUPM and git tags (checked 2026-10-05).

## Proxy mode or fork swap
| | Proxy mode | Fork swap |
|---|---|---|
| Works today | Yes | Yes: published for every platform (versions in each SDK guide) |
| Code change | 2 to 5 lines at startup | None; the manifest changes |
| Signature checks | Must be off (or informational); they would fail | Verify against FullRevenue Cloud's key; self-hosters use their own build or keep them off |
| Android diagnostics, paywall and ad events | Still go to RevenueCat | Go to your server |
| Web analytics events | Turn off, or they go to RevenueCat | Go to your server |
| Flutter web | Does not work | Works |
| Proxy URL | Required: `https://up.vocostar.com` for FullRevenue Cloud, or your own server | Not needed for FullRevenue Cloud (the default host); required when you self-host |

**Keys:** if you ran the [importer](https://up.vocostar.com/docs/migrate/importer.md), each app keeps its RevenueCat public key, so the `apiKey` lines below stay as they are. Otherwise use the keys FullRevenue shows for each app.

**Sync once:** `syncPurchases()` sends the device's store purchases to FullRevenue, so current subscribers keep access even where their history was not imported. On Google Play it also delivers any purchase token the importer could not find. Call it once, on the first launch after the update.

## iOS
```diff
 import RevenueCat

+// Point the SDK at your FullRevenue server; nothing else in the app changes. Set it before configure.
+Purchases.proxyURL = URL(string: "https://fullrevenue.example.com")!
-Purchases.configure(withAPIKey: "appl_...")
+Purchases.configure(
+    with: Configuration.Builder(withAPIKey: "appl_...")
+        // The default (informational) logs every FullRevenue response as failed signature verification.
+        .with(entitlementVerificationMode: .disabled)
+        .build()
+)
+// Once, after this update: send purchases made while the app talked to RevenueCat.
+_ = try? await Purchases.shared.syncPurchases()
```
Fork swap: `pod 'RevenueCat'` becomes `pod 'RevenueCat', '5.91.0'`, or the SPM URL becomes `https://github.com/RevenueCat/purchases-ios` at exact version `5.91.0`. `import RevenueCat` stays. Guide: [iOS](https://up.vocostar.com/docs/sdks/ios.md).

## Android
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
Fork swap:
```diff
-implementation("com.revenuecat.purchases:purchases:<version>")
+implementation("com.revenuecat.purchases:purchases:10.23.3")
```
Guide: [Android](https://up.vocostar.com/docs/sdks/android.md).

## React Native and Expo
```diff
 import { Platform } from "react-native";
 import Purchases from "react-native-purchases";

+// Point the SDK at your FullRevenue server; nothing else in the app changes. Await it before configure.
+await Purchases.setProxyURL("https://fullrevenue.example.com");
 Purchases.configure({
   apiKey: Platform.OS === "ios" ? "appl_..." : "goog_...",
-  entitlementVerificationMode: ENTITLEMENT_VERIFICATION_MODE.INFORMATIONAL,
+  // DISABLED is the React Native default; FullRevenue does not sign responses with RevenueCat's key.
 });
+// Once, after this update: send purchases made while the app talked to RevenueCat.
+await Purchases.syncPurchasesForResult();
```
Fork swap, in `package.json`:
```diff
-"react-native-purchases": "<version>",
+"react-native-purchases": "npm:react-native-purchases@10.10.2",
```
Guide: [React Native](https://up.vocostar.com/docs/sdks/react-native.md).

## Flutter
```diff
 import 'package:purchases_flutter/purchases_flutter.dart';

 Future<void> initPurchases() async {
+  // Point the SDK at your FullRevenue server; nothing else in the app changes. Await it before configure.
+  await Purchases.setProxyURL('https://fullrevenue.example.com');
   await Purchases.configure(PurchasesConfiguration(Platform.isIOS ? 'appl_...' : 'goog_...'));
+  // Once, after this update: send purchases made while the app talked to RevenueCat.
+  await Purchases.syncPurchases();
 }
```
Flutter web cannot use a proxy URL with the stock package. Fork swap, in `pubspec.yaml`:
```diff
-  purchases_flutter: ^<version>
+  purchases_flutter:
+    git:
+      url: https://github.com/fullappio/purchases-flutter.git
+      ref: 10.13.2-fullrevenue
```
Guide: [Flutter](https://up.vocostar.com/docs/sdks/flutter.md).

## Web (purchases-js)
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
Only Test Store (`test_`) keys buy inside purchases-js against FullRevenue; RevenueCat Billing (`rcb_`) and Paddle do not. For real web payments, use FullRevenue's hosted checkout on your Stripe account ([web billing](https://up.vocostar.com/docs/guides/web-billing.md)), or post purchases from your own Stripe checkout from your backend ([Stripe guide](https://up.vocostar.com/docs/guides/stripe.md)). Fork swap:
```diff
-"@revenuecat/purchases-js": "<version>",
+"@revenuecat/purchases-js": "npm:@revenuecat/purchases-js@1.67.0",
```
Guide: [Web](https://up.vocostar.com/docs/sdks/web.md).

## Capacitor and Ionic
```diff
-import { Purchases } from "@revenuecat/purchases-capacitor";
+import { ENTITLEMENT_VERIFICATION_MODE, Purchases } from "@revenuecat/purchases-capacitor";

+// Point the SDK at your FullRevenue server; nothing else in the app changes. Await it before configure.
+await Purchases.setProxyURL({ url: "https://fullrevenue.example.com" });
 await Purchases.configure({
   apiKey: isIOS ? "appl_..." : "goog_...",
+  // Capacitor passes no default, so the native default (informational signature checks) would apply.
+  entitlementVerificationMode: ENTITLEMENT_VERIFICATION_MODE.DISABLED,
 });
+// Once, after this update: send purchases made while the app talked to RevenueCat.
+await Purchases.syncPurchases();
```
Fork swap, only through the alias so Capacitor's native names stay:
```diff
-"@revenuecat/purchases-capacitor": "<version>",
+"@revenuecat/purchases-capacitor": "npm:@revenuecat/purchases-capacitor@13.6.1",
```
Guide: [Capacitor](https://up.vocostar.com/docs/sdks/capacitor.md).

## Kotlin Multiplatform
```diff
 fun initPurchases(apiKey: String) {
+    // Point the SDK at your FullRevenue server; nothing else in the app changes. A String, set before configure.
+    Purchases.proxyURL = "https://fullrevenue.example.com"
     Purchases.configure(PurchasesConfiguration(apiKey) {
+        // DISABLED is the KMP default; keep it, FullRevenue does not sign responses with RevenueCat's key.
+        verificationMode = EntitlementVerificationMode.DISABLED
     })
 }
```
Then call `Purchases.sharedInstance.awaitSyncPurchases()` once from a coroutine. Fork swap:
```diff
-implementation("com.revenuecat.purchases:purchases-kmp-core:<version>")
+implementation("com.revenuecat.purchases:purchases-kmp-core:3.10.1")
```
Guide: [Kotlin Multiplatform](https://up.vocostar.com/docs/sdks/kotlin-multiplatform.md).

## Unity
In the Inspector, on the GameObject that holds the **Purchases** component:

| Field | Before | After |
|---|---|---|
| Proxy URL | (empty) | `https://fullrevenue.example.com` |
| Entitlement Verification Mode | Informational | Disabled |

There is no public `SetProxyURL` method; the field applies also when you configure from code:
```diff
 var purchases = GetComponent<Purchases>();
-purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...").Build());
+purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...")
+    .SetEntitlementVerificationMode(Purchases.EntitlementVerificationMode.Disabled)
+    .Build());
+// Once, after this update: send purchases made while the app talked to RevenueCat.
+purchases.SyncPurchases();
```
Fork swap: OpenUPM package `com.revenuecat.purchases-unity` becomes `com.revenuecat.purchases-unity`. Guide: [Unity](https://up.vocostar.com/docs/sdks/unity.md).

## Cordova
```diff
 document.addEventListener("deviceready", () => {
+  // Point the SDK at your FullRevenue server; nothing else in the app changes. Call it before configure.
+  Purchases.setProxyURL("https://fullrevenue.example.com");
   Purchases.configureWith({ apiKey: device.platform === "iOS" ? "appl_..." : "goog_..." });
+  // Once, after this update: send purchases made while the app talked to RevenueCat.
+  Purchases.syncPurchases();
 });
```
Cordova has no option to turn off signature checks, so the SDK logs a verification failure for every FullRevenue response and still grants access. Fork swap: `cordova plugin add cordova-plugin-purchases`; the plugin id stays `cordova-plugin-purchases`. Guide: [Cordova](https://up.vocostar.com/docs/sdks/cordova.md).

## purchases-hybrid-common
No change. Apps never depend on it directly: the React Native, Flutter, Capacitor, Unity and Cordova packages bring it in, and their fork packages bring in FullRevenue's build. See [Hybrid common](https://up.vocostar.com/docs/sdks/hybrid-common.md).

## Related
- [All SDKs](https://up.vocostar.com/docs/sdks.md)
- [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md)
- [Cutover checklist](https://up.vocostar.com/docs/migrate/cutover-checklist.md)
- [What differs from RevenueCat](https://up.vocostar.com/docs/migrate/what-differs.md)
