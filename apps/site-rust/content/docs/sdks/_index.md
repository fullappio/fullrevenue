+++
title = "Which SDKs does FullRevenue have? | FullRevenue Docs"
description = "Flutter apps use the FullRevenue SDK; iOS, Android, React Native, the web, Capacitor, Kotlin Multiplatform, Unity and Cordova use the stock RevenueCat SDK with FullRevenue's proxy URL."
template = "docs-index.html"
sort_by = "none"

[extra]
section = "sdks"
path = "/docs/sdks"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Which SDKs does FullRevenue have? {#which-sdks-does-fullrevenue-have}

FullRevenue has an SDK for every platform: iOS and the other Apple platforms, Android, React Native and Expo, Flutter, the web, Capacitor and Ionic, Kotlin Multiplatform, Unity and Cordova. Install the one for your platform and pass your app's API key to `configure`. On FullRevenue Cloud nothing else is needed, because each SDK already calls `https://up.vocostar.com`. **All of them are released** (2026-10-02).

> **FullRevenue today:** only Flutter has a FullRevenue SDK, [fullappio/purchases-flutter](https://github.com/fullappio/purchases-flutter) (tags `<version>-fullrevenue`). On every other platform, install the stock RevenueCat SDK listed below and, before `configure`, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) and leave entitlement verification `disabled`: the stock SDK trusts RevenueCat's signing key, not FullRevenue's. Where this page says an SDK reaches FullRevenue with no proxy URL or trusts FullRevenue's key, that holds for the Flutter SDK only.

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account.

## Install the FullRevenue SDK for your platform<a class="h-anchor" href="#install-the-fullrevenue-sdk-for-your-platform" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#install-the-fullrevenue-sdk-for-your-platform}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Platform</th>
<th>Install (versions checked 2026-10-05)</th>
<th>Configure on FullRevenue Cloud</th>
<th>Guide</th>
</tr>
</thead>
<tbody>
<tr>
<td>iOS, macOS, tvOS, watchOS, visionOS</td>
<td>Swift Package Manager: <code>https://github.com/RevenueCat/purchases-ios</code>, exact version <code>5.91.0</code>, product <code>RevenueCat</code> (<code>RevenueCatUI</code> for paywalls). CocoaPods: <code>pod 'RevenueCat', '5.91.0'</code> (<code>RevenueCatUI</code> for paywalls)</td>
<td><code>Purchases.configure(withAPIKey: "appl_...")</code></td>
<td><a href="/docs/sdks/ios">iOS</a></td>
</tr>
<tr>
<td>Android</td>
<td>Maven Central: <code>implementation("com.revenuecat.purchases:purchases:10.23.3")</code> (<code>purchases-ui</code> for paywalls)</td>
<td><code>Purchases.configure(PurchasesConfiguration.Builder(this, "goog_...").build())</code> in <code>Application.onCreate()</code></td>
<td><a href="/docs/sdks/android">Android</a></td>
</tr>
<tr>
<td>React Native and Expo</td>
<td><code>npm install react-native-purchases@npm:react-native-purchases@10.10.2</code>. The alias keeps <code>import Purchases from "react-native-purchases"</code>. Paywalls: <code>react-native-purchases-ui@npm:react-native-purchases-ui@10.10.2</code></td>
<td><code>Purchases.configure({ apiKey: Platform.OS === "ios" ? "appl_..." : "goog_..." })</code>, with <code>Platform</code> from <code>react-native</code></td>
<td><a href="/docs/sdks/react-native">React Native</a></td>
</tr>
<tr>
<td>Flutter</td>
<td>Git dependency in <code>pubspec.yaml</code>: <code>https://github.com/fullappio/purchases-flutter.git</code> at <code>10.13.2-fullrevenue</code>. The pub.dev names belong to RevenueCat</td>
<td><code>await Purchases.configure(PurchasesConfiguration(kIsWeb ? 'test_...' : defaultTargetPlatform == TargetPlatform.iOS ? 'appl_...' : 'goog_...'))</code>, with <code>kIsWeb</code> and <code>defaultTargetPlatform</code> from <code>package:flutter/foundation.dart</code></td>
<td><a href="/docs/sdks/flutter">Flutter</a></td>
</tr>
<tr>
<td>Web (purchases-js)</td>
<td><code>npm install @revenuecat/purchases-js@1.67.0</code></td>
<td><code>Purchases.configure({ apiKey: "test_...", appUserId })</code>. Only Test Store keys buy through purchases-js today</td>
<td><a href="/docs/sdks/web">Web</a></td>
</tr>
<tr>
<td>Capacitor and Ionic</td>
<td><code>npm install @revenuecat/purchases-capacitor@npm:@revenuecat/purchases-capacitor@13.6.1</code>. The alias keeps the native names</td>
<td><code>await Purchases.configure({ apiKey: ... })</code></td>
<td><a href="/docs/sdks/capacitor">Capacitor</a></td>
</tr>
<tr>
<td>Kotlin Multiplatform</td>
<td>Maven Central: <code>implementation("com.revenuecat.purchases:purchases-kmp-core:3.10.1")</code></td>
<td><code>Purchases.configure(PurchasesConfiguration(apiKey))</code></td>
<td><a href="/docs/sdks/kotlin-multiplatform">Kotlin Multiplatform</a></td>
</tr>
<tr>
<td>Unity</td>
<td>OpenUPM: <code>openupm add com.google.external-dependency-manager</code> (the External Dependency Manager, which fetches the native libraries), then <code>openupm add com.revenuecat.purchases-unity</code> (9.11.1), or git tag <code>9.11.1</code></td>
<td>API keys on the <strong>Purchases</strong> component</td>
<td><a href="/docs/sdks/unity">Unity</a></td>
</tr>
<tr>
<td>Cordova</td>
<td><code>cordova plugin add cordova-plugin-purchases@8.2.3</code></td>
<td><code>Purchases.configureWith({ apiKey: ... })</code></td>
<td><a href="/docs/sdks/cordova">Cordova</a></td>
</tr>
</tbody>
</table></div>

The cross-platform SDKs (React Native, Flutter, Capacitor, Unity and Cordova) share a native layer, [purchases-hybrid-common](/docs/sdks/hybrid-common). The install pulls in FullRevenue's build of it (pods `PurchasesHybridCommon`, Maven `com.revenuecat.purchases:purchases-hybrid-common`, both 19.4.1). Apps never install it directly.

**Self-hosting:** also set the SDK's proxy URL to your server before `configure`, and set entitlement verification to `disabled`. Each SDK trusts FullRevenue Cloud's response-signing key, and a self-hosted server signs with its own key. The iOS, Android, Capacitor and Unity SDKs default to informational mode, so they need the setting. React Native, Flutter and Kotlin Multiplatform already default to `disabled`. Cordova has no setting for it, so it logs each response as a failed check and still grants access. Each guide shows the code. To verify against your own server, build the SDKs with your key. See [Trusted Entitlements](/docs/guides/trusted-entitlements).

## Switching from RevenueCat? Keep your SDK and change one line<a class="h-anchor" href="#switching-from-revenuecat-keep-your-sdk-and-change-one-line" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#switching-from-revenuecat-keep-your-sdk-and-change-one-line}
All nine RevenueCat app SDKs work with FullRevenue in **proxy mode**: you keep the SDK you ship, set one proxy URL before `configure`, and turn off signature checks. The RevenueCat SDK checks response signatures against RevenueCat's key, so every FullRevenue response reads as "verification failed" unless you turn the check off. The [importer](/docs/migrate/importer) copies each app's public key into FullRevenue, so builds you already shipped keep the same `appl_` or `goog_` key. See [Connect your app](/docs/getting-started/connect-your-app) and [Migrate from RevenueCat](/docs/migrate).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>SDK</th>
<th>Proxy mode today</th>
<th>How to set the proxy URL</th>
<th>Signature check default (RevenueCat SDK)</th>
<th>Guide</th>
</tr>
</thead>
<tbody>
<tr>
<td>iOS, macOS, tvOS, watchOS, visionOS</td>
<td>Yes</td>
<td><code>Purchases.proxyURL = URL(string: "...")!</code></td>
<td>Informational: logs a failure, still grants access. Set <code>.disabled</code></td>
<td><a href="/docs/sdks/ios">iOS</a></td>
</tr>
<tr>
<td>Android</td>
<td>Yes. Diagnostics, paywall events and ad events still go to RevenueCat</td>
<td><code>Purchases.proxyURL = URL("...")</code></td>
<td>Informational. Set <code>DISABLED</code></td>
<td><a href="/docs/sdks/android">Android</a></td>
</tr>
<tr>
<td>React Native and Expo</td>
<td>Yes, on iOS, Android, Expo Go and web</td>
<td><code>await Purchases.setProxyURL("...")</code></td>
<td>Disabled</td>
<td><a href="/docs/sdks/react-native">React Native</a></td>
</tr>
<tr>
<td>Flutter</td>
<td>Yes on iOS and Android. <strong>Not on Flutter web</strong> with RevenueCat's package</td>
<td><code>await Purchases.setProxyURL('...')</code></td>
<td>Disabled</td>
<td><a href="/docs/sdks/flutter">Flutter</a></td>
</tr>
<tr>
<td>Web (purchases-js)</td>
<td>Yes, with Test Store (<code>test_</code>) keys only</td>
<td><code>httpConfig: { proxyURL: "..." }</code> in <code>configure</code></td>
<td>No signature checks</td>
<td><a href="/docs/sdks/web">Web</a></td>
</tr>
<tr>
<td>Capacitor and Ionic</td>
<td>Yes</td>
<td><code>await Purchases.setProxyURL({ url: "..." })</code></td>
<td>No default passed, so the native informational default applies. Pass <code>DISABLED</code></td>
<td><a href="/docs/sdks/capacitor">Capacitor</a></td>
</tr>
<tr>
<td>Kotlin Multiplatform</td>
<td>Yes</td>
<td><code>Purchases.proxyURL = "..."</code> (a <code>String</code>)</td>
<td>Disabled</td>
<td><a href="/docs/sdks/kotlin-multiplatform">Kotlin Multiplatform</a></td>
</tr>
<tr>
<td>Unity</td>
<td>Yes</td>
<td>The <strong>Proxy URL</strong> field on the Purchases component</td>
<td>Informational. Set <strong>Disabled</strong> in the Inspector</td>
<td><a href="/docs/sdks/unity">Unity</a></td>
</tr>
<tr>
<td>Cordova</td>
<td>Yes</td>
<td><code>Purchases.setProxyURL("...")</code> before <code>configureWith</code></td>
<td>No option: logs a failure, still grants access</td>
<td><a href="/docs/sdks/cordova">Cordova</a></td>
</tr>
</tbody>
</table></div>

**Never use `ENFORCED` mode with a RevenueCat SDK against FullRevenue.** Every call would fail, because FullRevenue cannot sign with RevenueCat's key. After the update ships, call `syncPurchases()` once on its first launch, so current subscribers keep access. Each SDK guide shows the call.

## The FullRevenue SDKs are RevenueCat's releases plus FullRevenue's patches<a class="h-anchor" href="#the-fullrevenue-sdks-are-revenuecats-releases-plus-fullrevenues-patches" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-fullrevenue-sdks-are-revenuecats-releases-plus-fullrevenues-patches}
Each FullRevenue SDK lives in `github.com/fullappio/<repo>`. Releases are upstream release tags plus FullRevenue's patch commits, tagged `<upstream version>-fullrevenue`; the branch `fullrevenue/main-patches` follows upstream `main`. The patches change only these things:
- The default API host becomes `https://up.vocostar.com`, which is FullRevenue Cloud (live since 2026-09-30). Self-hosters still set the proxy URL.
- The SDK trusts FullRevenue's response-signing key instead of RevenueCat's.
- Registry names change (first table above). Module and package names that your code imports stay the same, so `import RevenueCat` and `com.revenuecat.purchases.*` work.
- Android: diagnostics, paywall events and ad events follow the proxy URL.
- purchases-js: analytics events follow `httpConfig.proxyURL`, and checkout reads "Secure checkout by FullRevenue".
- Flutter web: `Purchases.setProxyURL` works.
- Each README gets a banner saying the SDK is maintained by FullRevenue and not affiliated with RevenueCat.

Source: [`prd/sdk-forks/PRD.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/sdk-forks/PRD.md).

## Three SDKs bought a Test Store subscription on the web, and the native builds carry FullRevenue's host and key<a class="h-anchor" href="#three-sdks-bought-a-test-store-subscription-on-the-web-and-the-native-builds-carry-fullrevenues-host-and-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#three-sdks-bought-a-test-store-subscription-on-the-web-and-the-native-builds-carry-fullrevenues-host-and-key}
- **Purchases on the web (2026-10-02).** purchases-js from npm, Flutter web from its git tag and `react-native-purchases` from npm, running on the web, each bought a Test Store subscription against a FullRevenue server, and the server shows `pro` active.
- **Native builds.** iOS apps built with the published pods and Swift packages (Flutter, Capacitor and Cordova) carry `up.vocostar.com` and FullRevenue's signing key, and no RevenueCat host. The Android artifacts on Maven Central and the Kotlin Multiplatform iOS library do the same.
- **Not run yet.** The Unity package has not run in the Unity editor, and the React Native SDK's native iOS and Android builds are not verified.
- The unmodified RevenueCat iOS SDK 5.92 on an iPhone simulator and Android SDK 10.24 on an Android emulator pass configure, customer info, offerings, a Test Store purchase and `logIn` against FullRevenue ([`scripts/e2e`](https://github.com/fullappio/fullrevenue/tree/main/scripts/e2e)).
- A real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02: Apple's purchase sheet, Apple's notification into FullRevenue, an `INITIAL_PURCHASE` webhook, access unlocked in the app. Google Play sandbox purchases have not run end to end yet; Play handling is tested against a copy of Google's API.
- The [React Native Expo example](https://github.com/fullappio/fullrevenue) and the [purchases-js Vite example](https://github.com/fullappio/fullrevenue) run against FullRevenue with a Test Store key.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Connect your app](/docs/getting-started/connect-your-app)
- [Trusted Entitlements](/docs/guides/trusted-entitlements)
- [Test Store](/docs/guides/test-store)
- [SDK changes when you migrate](/docs/migrate/sdk-changes)
- [SDK endpoints](/docs/api/sdk-endpoints)
