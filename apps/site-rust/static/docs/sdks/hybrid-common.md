---
title: "What is purchases-hybrid-common, and do I need to install it?"
description: "purchases-hybrid-common is the shared native and TypeScript layer under the React Native, Flutter, Capacitor, Unity and Cordova SDKs. App developers never install it directly; the wrapper pulls it in."
url: https://up.vocostar.com/docs/sdks/hybrid-common
---

# What is purchases-hybrid-common, and do I need to install it?

> **FullRevenue today:** FullRevenue publishes no build of this SDK. Install the stock RevenueCat SDK, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) before `configure`, and leave entitlement verification `disabled`. Where this page names a FullRevenue fork, release or default host, it describes the former RevenueDot builds. Only Flutter has a FullRevenue SDK ([Flutter](/docs/sdks/flutter)).

`purchases-hybrid-common` is the shared layer that the cross-platform SDKs (React Native, Flutter, Capacitor, Unity and Cordova) sit on. It turns their calls into calls on the native iOS and Android SDKs. **You never install it yourself**: your wrapper depends on it. Installing the FullRevenue SDK for React Native, Flutter, Capacitor, Unity or Cordova pulls in FullRevenue's build of it.

## What it contains
| Part | What it does | FullRevenue fork package (version 19.4.1) | Keeps the name |
|---|---|---|---|
| iOS layer | Swift bridge over the iOS SDK | pods `PurchasesHybridCommon`, `PurchasesHybridCommonUI` | modules `PurchasesHybridCommon`, `PurchasesHybridCommonUI` |
| Android layer | Kotlin bridge over the Android SDK | Maven `com.revenuecat.purchases:purchases-hybrid-common` (and `-ui`) | Kotlin packages |
| TypeScript types | Shared types and enums such as `ENTITLEMENT_VERIFICATION_MODE` | npm `@revenuecat/purchases-typescript-internal` and `-esm` | installed through npm aliases, so imports stay `@revenuecat/...` |
| Web mappings | Runs purchases-js in browser mode (Expo Go, React Native web, Flutter web) | npm `@revenuecat/purchases-js-hybrid-mappings` | installed through an npm alias |

The fork is [github.com/RevenueCat/purchases-hybrid-common](https://github.com/RevenueCat/purchases-hybrid-common); release 19.4.1 is the tag `19.4.1`, which Swift Package Manager also uses. Published: both pods on CocoaPods trunk, `purchases-hybrid-common`, `-ui` and `-store-galaxy` on Maven Central, and `@revenuecat/purchases-typescript-internal` and `@revenuecat/purchases-js-hybrid-mappings` and `@revenuecat/purchases-typescript-internal-esm` on npm.

## Which wrappers use it
| Wrapper | Native layer | TypeScript or web packages | Fork pin |
|---|---|---|---|
| [React Native](https://up.vocostar.com/docs/sdks/react-native.md) | Yes | `purchases-typescript-internal`, `purchases-js-hybrid-mappings` | 19.4.1 |
| [Flutter](https://up.vocostar.com/docs/sdks/flutter.md) | Yes | A copy of the web mappings for Flutter web | 19.4.1 |
| [Capacitor](https://up.vocostar.com/docs/sdks/capacitor.md) | Yes | `purchases-typescript-internal-esm` | 19.4.1 |
| [Unity](https://up.vocostar.com/docs/sdks/unity.md) | Yes, through EDM4U | none | 19.4.1 |
| [Cordova](https://up.vocostar.com/docs/sdks/cordova.md) | Yes | none | 19.4.1 |

[Kotlin Multiplatform](https://up.vocostar.com/docs/sdks/kotlin-multiplatform.md) does not use it: it builds on the iOS and Android SDKs directly. The native [iOS](https://up.vocostar.com/docs/sdks/ios.md), [Android](https://up.vocostar.com/docs/sdks/android.md) and [web](https://up.vocostar.com/docs/sdks/web.md) SDKs do not use it either.

## How the forks fit together
The FullRevenue forks pin each other, so a wrapper fork gets the FullRevenue builds all the way down:
- The hybrid-common fork depends on FullRevenue's iOS fork (`RevenueCat` 5.91.0) and Android fork (`com.revenuecat.purchases:purchases` 10.23.0).
- The web mappings depend on FullRevenue's purchases-js fork through an npm alias.
- Every wrapper fork depends on hybrid-common 19.4.1.

Releases run in that order: iOS and Android first, then hybrid-common, then purchases-js and the web mappings, then the wrappers. All of them are published.

## Apps that keep RevenueCat's SDK change nothing here
- You do nothing here. The wrapper's `setProxyURL` and verification option pass through hybrid-common to the native SDK.
- With the stock wrappers, hybrid-common is RevenueCat's build, which trusts RevenueCat's signing key. That is why you turn verification off. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).

## Related
- [All SDKs](https://up.vocostar.com/docs/sdks.md)
- [SDK changes when you migrate](https://up.vocostar.com/docs/migrate/sdk-changes.md)
- [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md)
