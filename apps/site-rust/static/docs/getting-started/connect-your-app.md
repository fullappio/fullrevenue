---
title: "How do I connect my app to FullRevenue?"
description: "Install the FullRevenue SDK for your platform and pass your app's key; on FullRevenue Cloud nothing else is needed. An app switching from RevenueCat can instead keep its SDK and set one line, and the importer keeps its RevenueCat API keys working."
url: https://up.vocostar.com/docs/getting-started/connect-your-app
---

# How do I connect my app to FullRevenue?

Install the FullRevenue SDK for your platform and pass your app's API key to `configure`. On FullRevenue Cloud that is all the setup, because the SDK already calls `https://up.vocostar.com`. This is the way for new apps. It is also the way for any app that wants the SDK to verify that each response came from FullRevenue and to send nothing to RevenueCat's hosts. An app that already ships the RevenueCat SDK can instead keep it and set one line, the **proxy URL**. When such an app switches, the importer lets versions already in users' hands keep their **RevenueCat API keys**.

| Way | Who it is for | What you change in the app | What you get | Status (2026-10-02) |
|---|---|---|---|---|
| [Install the FullRevenue SDK](#install-the-fullrevenue-sdk-and-pass-your-key) | **Every new app (the default)** | Add the package and pass your app's key | Signed responses verify against FullRevenue Cloud; no traffic to RevenueCat's hosts | Released for all ten SDKs |
| [Keep the RevenueCat SDK and set one line](#switching-from-revenuecat-keep-your-sdk-and-set-one-line) | Apps switching from RevenueCat | One setting, the proxy URL, plus the verification mode | Purchases, customer info and offerings go to FullRevenue. Some diagnostics and analytics still go to RevenueCat ([known limits](https://up.vocostar.com/docs/help/known-issues.md#sdk-features)) | Works with every RevenueCat app SDK |
| [Keep your RevenueCat keys](#keep-your-revenuecat-api-keys) | Apps switching from RevenueCat | Nothing | App versions already in users' hands keep working | Works (importer) |

## Install the FullRevenue SDK and pass your key
```swift
// iOS: Swift package github.com/RevenueCat/purchases-ios at 5.91.0, or pod 'RevenueCat', '5.91.0'.
import RevenueCat

Purchases.configure(withAPIKey: "appl_...")
```
```kotlin
// Android: implementation("com.revenuecat.purchases:purchases:10.23.3"), then in Application.onCreate():
Purchases.configure(PurchasesConfiguration.Builder(this, "goog_...").build())
```
```ts
// React Native and Expo: npm install react-native-purchases@npm:react-native-purchases@10.10.2
import { Platform } from "react-native";
import Purchases from "react-native-purchases";

Purchases.configure({ apiKey: Platform.OS === "ios" ? "appl_..." : "goog_..." });
```

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account. It keeps the names your code imports (`import RevenueCat`, `com.revenuecat.purchases.*`, `package:purchases_flutter`). These changes matter to your app:

- Each SDK calls `https://up.vocostar.com` (FullRevenue Cloud) by default, so a Cloud project needs no proxy URL.
- Each SDK trusts FullRevenue's response-signing key, so entitlement verification reports `VERIFIED` against FullRevenue Cloud.
- The Android SDK and purchases-js send their diagnostics and events to FullRevenue too.
- The proxy URL works on Flutter web.

There is a FullRevenue SDK for iOS, Android, React Native and Expo, Flutter, the web, Capacitor and Ionic, Kotlin Multiplatform, Unity and Cordova. The install line for each one is in [Which SDKs does FullRevenue have?](https://up.vocostar.com/docs/sdks.md): CocoaPods and Swift packages for iOS, Maven Central for Android and Kotlin Multiplatform, npm for the web, React Native, Capacitor and Cordova, a git tag for Flutter, and OpenUPM for Unity.

**Self-hosting:** also set the SDK's proxy URL to your server before `configure`, and set entitlement verification to `disabled`. A self-hosted server signs with its own key, so the official builds only verify against FullRevenue Cloud. The iOS, Android, Capacitor and Unity SDKs default to informational mode, which would log every response from your server as a failed check, so they need the setting. React Native, Flutter and Kotlin Multiplatform already default to `disabled`. Cordova has no setting for it, so it logs the failed checks and still grants access. Each [SDK guide](https://up.vocostar.com/docs/sdks.md) shows the code. To verify against your own server, build the SDKs with your key; see [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md#verify-against-your-own-server).

## Switching from RevenueCat? Keep your SDK and set one line
An app that already ships the RevenueCat SDK can keep it. Set the SDK's proxy URL to FullRevenue (`https://up.vocostar.com` for FullRevenue Cloud, or your own server) and turn its signature check off. That is **proxy mode**, and it works with every RevenueCat app SDK.

[![Watch the 1:18 walkthrough of connecting an app to FullRevenue](https://up.vocostar.com/videos/fullrevenue-connect-your-app.webp)](https://up.vocostar.com/videos/fullrevenue-connect-your-app.mp4)

*Watch the 1:18 walkthrough of proxy mode, or [on YouTube](https://www.youtube.com/watch?v=M_D0YodECkU). [Watch page](https://up.vocostar.com/watch/fullrevenue-connect-your-app).*

```swift
// iOS. Keep the RevenueCat SDK and point it at your FullRevenue server; nothing else in the app changes.
Purchases.proxyURL = URL(string: "https://fullrevenue.example.com")!
Purchases.configure(with: Configuration.Builder(withAPIKey: "appl_...").with(entitlementVerificationMode: .disabled).build())
```
```kotlin
// Android. Keep the RevenueCat SDK and point it at your FullRevenue server; nothing else in the app changes.
Purchases.proxyURL = URL("https://fullrevenue.example.com")
Purchases.configure(PurchasesConfiguration.Builder(context, "goog_...").entitlementVerificationMode(EntitlementVerificationMode.DISABLED).build())
```
```ts
// React Native and Expo. Keep the RevenueCat SDK and point it at your FullRevenue server; nothing else in the app changes.
import { Platform } from "react-native";
import Purchases from "react-native-purchases";

await Purchases.setProxyURL("https://fullrevenue.example.com");
Purchases.configure({ apiKey: Platform.OS === "ios" ? "appl_..." : "goog_..." });
```

- **Set the proxy URL before `configure`.** The SDK reads it once. For FullRevenue Cloud it is `https://up.vocostar.com`.
- **Turn entitlement verification off.** The RevenueCat SDK checks responses against RevenueCat's signing key. FullRevenue cannot sign with that key, so iOS and Android would report every response as `FAILED` in their default informational mode. Access still works, but the logs fill with errors. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).
- **Use the keys FullRevenue gives each app** (`appl_`, `goog_`, `test_` ...), or keep your RevenueCat keys as described below.
- **Known limits.** The RevenueCat Android SDK still sends diagnostics, paywall events and ad events to RevenueCat's hosts. RevenueCat's purchases-js sends analytics to RevenueCat unless you set `flags: { collectAnalyticsEvents: false }`. Flutter's web build ignores the proxy URL.
- **You can swap in the FullRevenue SDK later**, in any release. It is a package change, because it keeps every import name.

Every SDK's exact call is in its guide: [iOS](https://up.vocostar.com/docs/sdks/ios.md), [Android](https://up.vocostar.com/docs/sdks/android.md), [React Native](https://up.vocostar.com/docs/sdks/react-native.md), [Flutter](https://up.vocostar.com/docs/sdks/flutter.md), [Web](https://up.vocostar.com/docs/sdks/web.md), [Capacitor](https://up.vocostar.com/docs/sdks/capacitor.md), [Kotlin Multiplatform](https://up.vocostar.com/docs/sdks/kotlin-multiplatform.md), [Unity](https://up.vocostar.com/docs/sdks/unity.md), [Cordova](https://up.vocostar.com/docs/sdks/cordova.md).

## Keep your RevenueCat API keys
Apps already in the store send their RevenueCat public key (`appl_...`, `goog_...`). The [importer](https://up.vocostar.com/docs/migrate/importer.md) sets each FullRevenue app's public key to that same string, so old app versions work against FullRevenue the moment you point traffic at it. You can also do it for one app with the API:

```bash
curl -s -X POST "$FULLREVENUE_URL/v2/projects/$PROJECT_ID/import/apps/$APP_ID/public_key" \
  -H "Authorization: Bearer $SECRET_KEY" -H "Content-Type: application/json" \
  -d '{"public_key":"appl_YourExistingRevenueCatKey"}'
```

Old app versions still call RevenueCat's API until they update, because the proxy URL lives in the app. That is why a migration runs both systems side by side for a while. See [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).

## New apps install the FullRevenue SDK; switching apps can start with one line
- **New app, or new to in-app purchases:** install the FullRevenue SDK and test with the Test Store. See the [Quickstart](https://up.vocostar.com/docs/getting-started/quickstart.md).
- **Already selling with your own StoreKit or Google Play Billing code:** [import your products](https://up.vocostar.com/docs/guides/import-products.md) from App Store Connect, Google Play or Stripe, install the FullRevenue SDK, and call `syncPurchases()` once on the first launch of the update. It sends the device's existing store purchases to FullRevenue, so current subscribers keep access. Store notifications keep them current after that.
- **You rely on entitlement verification:** install the FullRevenue SDK. When you self-host, build it with your server's key.
- **Self-hosting:** install the FullRevenue SDK, set its proxy URL to your server and set entitlement verification to `disabled`.
- **Moving a live app from RevenueCat:** use proxy mode or the FullRevenue SDK in the next release, keep your RevenueCat keys through the importer, and run both systems side by side in a [dual run](https://up.vocostar.com/docs/migrate/dual-run.md) until most users have updated.

## Related
- [Quickstart](https://up.vocostar.com/docs/getting-started/quickstart.md)
- [SDK guides](https://up.vocostar.com/docs/sdks.md)
- [Which key goes where](https://up.vocostar.com/docs/concepts/projects-and-apps.md#which-key-goes-where)
- [Why we forked the RevenueCat SDKs](https://up.vocostar.com/blog/why-we-forked-the-revenuecat-sdks.md)
