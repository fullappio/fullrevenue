+++
title = "What is purchases-hybrid-common, and do I need to install it?"
description = "purchases-hybrid-common is the shared native and TypeScript layer under the React Native, Flutter, Capacitor, Unity and Cordova SDKs."
template = "doc-sdks.html"
sort_by = "none"

[extra]
section = "sdks"
slug = "hybrid-common"
path = "/docs/sdks/hybrid-common"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What is purchases-hybrid-common, and do I need to install it? {#what-is-purchases-hybrid-common-and-do-i-need-to-install-it}

> **FullRevenue today:** FullRevenue publishes no build of this SDK. Install the stock RevenueCat SDK, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) before `configure`, and leave entitlement verification `disabled`. Where this page names a FullRevenue fork, release or default host, it describes the former RevenueDot builds. Only Flutter has a FullRevenue SDK ([Flutter](/docs/sdks/flutter)).

`purchases-hybrid-common` is the shared layer that the cross-platform SDKs (React Native, Flutter, Capacitor, Unity and Cordova) sit on. It turns their calls into calls on the native iOS and Android SDKs. **You never install it yourself**: your wrapper depends on it. Installing the FullRevenue SDK for React Native, Flutter, Capacitor, Unity or Cordova pulls in FullRevenue's build of it.

## What it contains<a class="h-anchor" href="#what-it-contains" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-it-contains}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Part</th>
<th>What it does</th>
<th>FullRevenue fork package (version 19.4.1)</th>
<th>Keeps the name</th>
</tr>
</thead>
<tbody>
<tr>
<td>iOS layer</td>
<td>Swift bridge over the iOS SDK</td>
<td>pods <code>PurchasesHybridCommon</code>, <code>PurchasesHybridCommonUI</code></td>
<td>modules <code>PurchasesHybridCommon</code>, <code>PurchasesHybridCommonUI</code></td>
</tr>
<tr>
<td>Android layer</td>
<td>Kotlin bridge over the Android SDK</td>
<td>Maven <code>com.revenuecat.purchases:purchases-hybrid-common</code> (and <code>-ui</code>)</td>
<td>Kotlin packages</td>
</tr>
<tr>
<td>TypeScript types</td>
<td>Shared types and enums such as <code>ENTITLEMENT_VERIFICATION_MODE</code></td>
<td>npm <code>@revenuecat/purchases-typescript-internal</code> and <code>-esm</code></td>
<td>installed through npm aliases, so imports stay <code>@revenuecat/...</code></td>
</tr>
<tr>
<td>Web mappings</td>
<td>Runs purchases-js in browser mode (Expo Go, React Native web, Flutter web)</td>
<td>npm <code>@revenuecat/purchases-js-hybrid-mappings</code></td>
<td>installed through an npm alias</td>
</tr>
</tbody>
</table></div>

The fork is [github.com/RevenueCat/purchases-hybrid-common](https://github.com/RevenueCat/purchases-hybrid-common); release 19.4.1 is the tag `19.4.1`, which Swift Package Manager also uses. Published: both pods on CocoaPods trunk, `purchases-hybrid-common`, `-ui` and `-store-galaxy` on Maven Central, and `@revenuecat/purchases-typescript-internal` and `@revenuecat/purchases-js-hybrid-mappings` and `@revenuecat/purchases-typescript-internal-esm` on npm.

## Which wrappers use it<a class="h-anchor" href="#which-wrappers-use-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-wrappers-use-it}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Wrapper</th>
<th>Native layer</th>
<th>TypeScript or web packages</th>
<th>Fork pin</th>
</tr>
</thead>
<tbody>
<tr>
<td><a href="/docs/sdks/react-native">React Native</a></td>
<td>Yes</td>
<td><code>purchases-typescript-internal</code>, <code>purchases-js-hybrid-mappings</code></td>
<td>19.4.1</td>
</tr>
<tr>
<td><a href="/docs/sdks/flutter">Flutter</a></td>
<td>Yes</td>
<td>A copy of the web mappings for Flutter web</td>
<td>19.4.1</td>
</tr>
<tr>
<td><a href="/docs/sdks/capacitor">Capacitor</a></td>
<td>Yes</td>
<td><code>purchases-typescript-internal-esm</code></td>
<td>19.4.1</td>
</tr>
<tr>
<td><a href="/docs/sdks/unity">Unity</a></td>
<td>Yes, through EDM4U</td>
<td>none</td>
<td>19.4.1</td>
</tr>
<tr>
<td><a href="/docs/sdks/cordova">Cordova</a></td>
<td>Yes</td>
<td>none</td>
<td>19.4.1</td>
</tr>
</tbody>
</table></div>

[Kotlin Multiplatform](/docs/sdks/kotlin-multiplatform) does not use it: it builds on the iOS and Android SDKs directly. The native [iOS](/docs/sdks/ios), [Android](/docs/sdks/android) and [web](/docs/sdks/web) SDKs do not use it either.

## How the forks fit together<a class="h-anchor" href="#how-the-forks-fit-together" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-the-forks-fit-together}
The FullRevenue forks pin each other, so a wrapper fork gets the FullRevenue builds all the way down:
- The hybrid-common fork depends on FullRevenue's iOS fork (`RevenueCat` 5.91.0) and Android fork (`com.revenuecat.purchases:purchases` 10.23.0).
- The web mappings depend on FullRevenue's purchases-js fork through an npm alias.
- Every wrapper fork depends on hybrid-common 19.4.1.

Releases run in that order: iOS and Android first, then hybrid-common, then purchases-js and the web mappings, then the wrappers. All of them are published.

## Apps that keep RevenueCat's SDK change nothing here<a class="h-anchor" href="#apps-that-keep-revenuecats-sdk-change-nothing-here" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#apps-that-keep-revenuecats-sdk-change-nothing-here}
- You do nothing here. The wrapper's `setProxyURL` and verification option pass through hybrid-common to the native SDK.
- With the stock wrappers, hybrid-common is RevenueCat's build, which trusts RevenueCat's signing key. That is why you turn verification off. See [Trusted Entitlements](/docs/guides/trusted-entitlements).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [All SDKs](/docs/sdks)
- [SDK changes when you migrate](/docs/migrate/sdk-changes)
- [Trusted Entitlements](/docs/guides/trusted-entitlements)
