---
title: "Which SDKs does FullRevenue have?"
description: "Flutter apps use the FullRevenue SDK; iOS, Android, React Native, the web, Capacitor, Kotlin Multiplatform, Unity and Cordova use the stock RevenueCat SDK with FullRevenue's proxy URL."
url: https://up.vocostar.com/docs/sdks
---

# Which SDKs does FullRevenue have?

FullRevenue has an SDK for every platform: iOS and the other Apple platforms, Android, React Native and Expo, Flutter, the web, Capacitor and Ionic, Kotlin Multiplatform, Unity and Cordova. Install the one for your platform and pass your app's API key to `configure`. On FullRevenue Cloud nothing else is needed, because each SDK already calls `https://up.vocostar.com`. **All of them are released** (2026-10-02).

> **FullRevenue today:** only Flutter has a FullRevenue SDK, [fullappio/purchases-flutter](https://github.com/fullappio/purchases-flutter) (tags `<version>-fullrevenue`). On every other platform, install the stock RevenueCat SDK listed below and, before `configure`, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) and leave entitlement verification `disabled`: the stock SDK trusts RevenueCat's signing key, not FullRevenue's. Where this page says an SDK reaches FullRevenue with no proxy URL or trusts FullRevenue's key, that holds for the Flutter SDK only.

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account.

## Install the FullRevenue SDK for your platform
| Platform | Install (versions checked 2026-10-05) | Configure on FullRevenue Cloud | Guide |
|---|---|---|---|
| iOS, macOS, tvOS, watchOS, visionOS | Swift Package Manager: `https://github.com/RevenueCat/purchases-ios`, exact version `5.91.0`, product `RevenueCat` (`RevenueCatUI` for paywalls). CocoaPods: `pod 'RevenueCat', '5.91.0'` (`RevenueCatUI` for paywalls) | `Purchases.configure(withAPIKey: "appl_...")` | [iOS](https://up.vocostar.com/docs/sdks/ios.md) |
| Android | Maven Central: `implementation("com.revenuecat.purchases:purchases:10.23.3")` (`purchases-ui` for paywalls) | `Purchases.configure(PurchasesConfiguration.Builder(this, "goog_...").build())` in `Application.onCreate()` | [Android](https://up.vocostar.com/docs/sdks/android.md) |
| React Native and Expo | `npm install react-native-purchases@npm:react-native-purchases@10.10.2`. The alias keeps `import Purchases from "react-native-purchases"`. Paywalls: `react-native-purchases-ui@npm:react-native-purchases-ui@10.10.2` | `Purchases.configure({ apiKey: Platform.OS === "ios" ? "appl_..." : "goog_..." })`, with `Platform` from `react-native` | [React Native](https://up.vocostar.com/docs/sdks/react-native.md) |
| Flutter | Git dependency in `pubspec.yaml`: `https://github.com/fullappio/purchases-flutter.git` at `10.13.2-fullrevenue`. The pub.dev names belong to RevenueCat | `await Purchases.configure(PurchasesConfiguration(kIsWeb ? 'test_...' : defaultTargetPlatform == TargetPlatform.iOS ? 'appl_...' : 'goog_...'))`, with `kIsWeb` and `defaultTargetPlatform` from `package:flutter/foundation.dart` | [Flutter](https://up.vocostar.com/docs/sdks/flutter.md) |
| Web (purchases-js) | `npm install @revenuecat/purchases-js@1.67.0` | `Purchases.configure({ apiKey: "test_...", appUserId })`. Only Test Store keys buy through purchases-js today | [Web](https://up.vocostar.com/docs/sdks/web.md) |
| Capacitor and Ionic | `npm install @revenuecat/purchases-capacitor@npm:@revenuecat/purchases-capacitor@13.6.1`. The alias keeps the native names | `await Purchases.configure({ apiKey: ... })` | [Capacitor](https://up.vocostar.com/docs/sdks/capacitor.md) |
| Kotlin Multiplatform | Maven Central: `implementation("com.revenuecat.purchases:purchases-kmp-core:3.10.1")` | `Purchases.configure(PurchasesConfiguration(apiKey))` | [Kotlin Multiplatform](https://up.vocostar.com/docs/sdks/kotlin-multiplatform.md) |
| Unity | OpenUPM: `openupm add com.google.external-dependency-manager` (the External Dependency Manager, which fetches the native libraries), then `openupm add com.revenuecat.purchases-unity` (9.11.1), or git tag `9.11.1` | API keys on the **Purchases** component | [Unity](https://up.vocostar.com/docs/sdks/unity.md) |
| Cordova | `cordova plugin add cordova-plugin-purchases@8.2.3` | `Purchases.configureWith({ apiKey: ... })` | [Cordova](https://up.vocostar.com/docs/sdks/cordova.md) |

The cross-platform SDKs (React Native, Flutter, Capacitor, Unity and Cordova) share a native layer, [purchases-hybrid-common](https://up.vocostar.com/docs/sdks/hybrid-common.md). The install pulls in FullRevenue's build of it (pods `PurchasesHybridCommon`, Maven `com.revenuecat.purchases:purchases-hybrid-common`, both 19.4.1). Apps never install it directly.

**Self-hosting:** also set the SDK's proxy URL to your server before `configure`, and set entitlement verification to `disabled`. Each SDK trusts FullRevenue Cloud's response-signing key, and a self-hosted server signs with its own key. The iOS, Android, Capacitor and Unity SDKs default to informational mode, so they need the setting. React Native, Flutter and Kotlin Multiplatform already default to `disabled`. Cordova has no setting for it, so it logs each response as a failed check and still grants access. Each guide shows the code. To verify against your own server, build the SDKs with your key. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).

## Switching from RevenueCat? Keep your SDK and change one line
All nine RevenueCat app SDKs work with FullRevenue in **proxy mode**: you keep the SDK you ship, set one proxy URL before `configure`, and turn off signature checks. The RevenueCat SDK checks response signatures against RevenueCat's key, so every FullRevenue response reads as "verification failed" unless you turn the check off. The [importer](https://up.vocostar.com/docs/migrate/importer.md) copies each app's public key into FullRevenue, so builds you already shipped keep the same `appl_` or `goog_` key. See [Connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app.md) and [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).

| SDK | Proxy mode today | How to set the proxy URL | Signature check default (RevenueCat SDK) | Guide |
|---|---|---|---|---|
| iOS, macOS, tvOS, watchOS, visionOS | Yes | `Purchases.proxyURL = URL(string: "...")!` | Informational: logs a failure, still grants access. Set `.disabled` | [iOS](https://up.vocostar.com/docs/sdks/ios.md) |
| Android | Yes. Diagnostics, paywall events and ad events still go to RevenueCat | `Purchases.proxyURL = URL("...")` | Informational. Set `DISABLED` | [Android](https://up.vocostar.com/docs/sdks/android.md) |
| React Native and Expo | Yes, on iOS, Android, Expo Go and web | `await Purchases.setProxyURL("...")` | Disabled | [React Native](https://up.vocostar.com/docs/sdks/react-native.md) |
| Flutter | Yes on iOS and Android. **Not on Flutter web** with RevenueCat's package | `await Purchases.setProxyURL('...')` | Disabled | [Flutter](https://up.vocostar.com/docs/sdks/flutter.md) |
| Web (purchases-js) | Yes, with Test Store (`test_`) keys only | `httpConfig: { proxyURL: "..." }` in `configure` | No signature checks | [Web](https://up.vocostar.com/docs/sdks/web.md) |
| Capacitor and Ionic | Yes | `await Purchases.setProxyURL({ url: "..." })` | No default passed, so the native informational default applies. Pass `DISABLED` | [Capacitor](https://up.vocostar.com/docs/sdks/capacitor.md) |
| Kotlin Multiplatform | Yes | `Purchases.proxyURL = "..."` (a `String`) | Disabled | [Kotlin Multiplatform](https://up.vocostar.com/docs/sdks/kotlin-multiplatform.md) |
| Unity | Yes | The **Proxy URL** field on the Purchases component | Informational. Set **Disabled** in the Inspector | [Unity](https://up.vocostar.com/docs/sdks/unity.md) |
| Cordova | Yes | `Purchases.setProxyURL("...")` before `configureWith` | No option: logs a failure, still grants access | [Cordova](https://up.vocostar.com/docs/sdks/cordova.md) |

**Never use `ENFORCED` mode with a RevenueCat SDK against FullRevenue.** Every call would fail, because FullRevenue cannot sign with RevenueCat's key. After the update ships, call `syncPurchases()` once on its first launch, so current subscribers keep access. Each SDK guide shows the call.

## The FullRevenue SDKs are RevenueCat's releases plus FullRevenue's patches
Each FullRevenue SDK lives in `github.com/fullappio/<repo>`. Releases are upstream release tags plus FullRevenue's patch commits, tagged `<upstream version>-fullrevenue`; the branch `fullrevenue/main-patches` follows upstream `main`. The patches change only these things:
- The default API host becomes `https://up.vocostar.com`, which is FullRevenue Cloud (live since 2026-09-30). Self-hosters still set the proxy URL.
- The SDK trusts FullRevenue's response-signing key instead of RevenueCat's.
- Registry names change (first table above). Module and package names that your code imports stay the same, so `import RevenueCat` and `com.revenuecat.purchases.*` work.
- Android: diagnostics, paywall events and ad events follow the proxy URL.
- purchases-js: analytics events follow `httpConfig.proxyURL`, and checkout reads "Secure checkout by FullRevenue".
- Flutter web: `Purchases.setProxyURL` works.
- Each README gets a banner saying the SDK is maintained by FullRevenue and not affiliated with RevenueCat.

Source: [`prd/sdk-forks/PRD.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/sdk-forks/PRD.md).

## Three SDKs bought a Test Store subscription on the web, and the native builds carry FullRevenue's host and key
- **Purchases on the web (2026-10-02).** purchases-js from npm, Flutter web from its git tag and `react-native-purchases` from npm, running on the web, each bought a Test Store subscription against a FullRevenue server, and the server shows `pro` active.
- **Native builds.** iOS apps built with the published pods and Swift packages (Flutter, Capacitor and Cordova) carry `up.vocostar.com` and FullRevenue's signing key, and no RevenueCat host. The Android artifacts on Maven Central and the Kotlin Multiplatform iOS library do the same.
- **Not run yet.** The Unity package has not run in the Unity editor, and the React Native SDK's native iOS and Android builds are not verified.
- The unmodified RevenueCat iOS SDK 5.92 on an iPhone simulator and Android SDK 10.24 on an Android emulator pass configure, customer info, offerings, a Test Store purchase and `logIn` against FullRevenue ([`scripts/e2e`](https://github.com/fullappio/fullrevenue/tree/main/scripts/e2e)).
- A real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02: Apple's purchase sheet, Apple's notification into FullRevenue, an `INITIAL_PURCHASE` webhook, access unlocked in the app. Google Play sandbox purchases have not run end to end yet; Play handling is tested against a copy of Google's API.
- The [React Native Expo example](https://github.com/fullappio/fullrevenue) and the [purchases-js Vite example](https://github.com/fullappio/fullrevenue) run against FullRevenue with a Test Store key.

## Related
- [Connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app.md)
- [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md)
- [Test Store](https://up.vocostar.com/docs/guides/test-store.md)
- [SDK changes when you migrate](https://up.vocostar.com/docs/migrate/sdk-changes.md)
- [SDK endpoints](https://up.vocostar.com/docs/api/sdk-endpoints.md)
