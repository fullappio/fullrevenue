+++
title = "What do I change in my app&#39;s SDK code to move to FullRevenue?"
description = "In proxy mode, set the proxy URL before configure, turn off signature checks and sync purchases once. With a fork, swap the package and keep your code."
template = "doc-migrate.html"
sort_by = "none"

[extra]
section = "migrate"
slug = "sdk-changes"
path = "/docs/migrate/sdk-changes"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What do I change in my app's SDK code to move to FullRevenue? {#what-do-i-change-in-my-apps-sdk-code-to-move-to-fullrevenue}

In **proxy mode** you add a few lines: set the proxy URL before `configure`, turn off signature checks, and call `syncPurchases()` once after the update. With a **fork**, you swap the package in your manifest and keep every line of code. Both work today: the FullRevenue SDK forks for all ten SDKs are published on CocoaPods, Swift Package Manager, Maven Central, npm, OpenUPM and git tags (checked 2026-10-05).

## Proxy mode or fork swap<a class="h-anchor" href="#proxy-mode-or-fork-swap" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#proxy-mode-or-fork-swap}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Proxy mode</th>
<th>Fork swap</th>
</tr>
</thead>
<tbody>
<tr>
<td>Works today</td>
<td>Yes</td>
<td>Yes: published for every platform (versions in each SDK guide)</td>
</tr>
<tr>
<td>Code change</td>
<td>2 to 5 lines at startup</td>
<td>None; the manifest changes</td>
</tr>
<tr>
<td>Signature checks</td>
<td>Must be off (or informational); they would fail</td>
<td>Verify against FullRevenue Cloud's key; self-hosters use their own build or keep them off</td>
</tr>
<tr>
<td>Android diagnostics, paywall and ad events</td>
<td>Still go to RevenueCat</td>
<td>Go to your server</td>
</tr>
<tr>
<td>Web analytics events</td>
<td>Turn off, or they go to RevenueCat</td>
<td>Go to your server</td>
</tr>
<tr>
<td>Flutter web</td>
<td>Does not work</td>
<td>Works</td>
</tr>
<tr>
<td>Proxy URL</td>
<td>Required: <code>https://up.vocostar.com</code> for FullRevenue Cloud, or your own server</td>
<td>Not needed for FullRevenue Cloud (the default host); required when you self-host</td>
</tr>
</tbody>
</table></div>

**Keys:** if you ran the [importer](/docs/migrate/importer), each app keeps its RevenueCat public key, so the `apiKey` lines below stay as they are. Otherwise use the keys FullRevenue shows for each app.

**Sync once:** `syncPurchases()` sends the device's store purchases to FullRevenue, so current subscribers keep access even where their history was not imported. On Google Play it also delivers any purchase token the importer could not find. Call it once, on the first launch after the update.

## iOS<a class="h-anchor" href="#ios" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#ios}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> import RevenueCat</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Point the SDK at your FullRevenue server; nothing else in the app changes. Set it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+Purchases.proxyURL = URL(string: "https://fullrevenue.example.com")!</span></span>&#10;<span class="line"><span style="color:var(--code-deleted)">-Purchases.configure(withAPIKey: "appl_...")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+Purchases.configure(</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    with: Configuration.Builder(withAPIKey: "appl_...")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+        // The default (informational) logs every FullRevenue response as failed signature verification.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+        .with(entitlementVerificationMode: .disabled)</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+        .build()</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+)</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+_ = try? await Purchases.shared.syncPurchases()</span></span></code></pre></div><p>Fork swap: <code>pod 'RevenueCat'</code> becomes <code>pod 'RevenueCat', '5.91.0'</code>, or the SPM URL becomes <code>https://github.com/RevenueCat/purchases-ios</code> at exact version <code>5.91.0</code>. <code>import RevenueCat</code> stays. Guide: <a href="/docs/sdks/ios">iOS</a>.</p>

## Android<a class="h-anchor" href="#android" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#android}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> override fun onCreate() {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">     super.onCreate()</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    // Point the SDK at your FullRevenue server; nothing else in the app changes. Must be set before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    Purchases.proxyURL = URL("https://fullrevenue.example.com")</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">     Purchases.configure(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">         PurchasesConfiguration.Builder(this, "goog_...")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+            // The default (INFORMATIONAL) logs every FullRevenue response as failed signature verification.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+            .entitlementVerificationMode(EntitlementVerificationMode.DISABLED)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">             .build()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">     )</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    // Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    Purchases.sharedInstance.syncPurchases()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> }</span></span></code></pre></div><p>Fork swap:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-implementation("com.revenuecat.purchases:purchases:&#x3C;version>")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+implementation("com.revenuecat.purchases:purchases:10.23.3")</span></span></code></pre></div><p>Guide: <a href="/docs/sdks/android">Android</a>.</p>

## React Native and Expo<a class="h-anchor" href="#react-native-and-expo" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#react-native-and-expo}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> import { Platform } from "react-native";</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> import Purchases from "react-native-purchases";</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Point the SDK at your FullRevenue server; nothing else in the app changes. Await it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+await Purchases.setProxyURL("https://fullrevenue.example.com");</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> Purchases.configure({</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">   apiKey: Platform.OS === "ios" ? "appl_..." : "goog_...",</span></span>&#10;<span class="line"><span style="color:var(--code-deleted)">-  entitlementVerificationMode: ENTITLEMENT_VERIFICATION_MODE.INFORMATIONAL,</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // DISABLED is the React Native default; FullRevenue does not sign responses with RevenueCat's key.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+await Purchases.syncPurchasesForResult();</span></span></code></pre></div><p>Fork swap, in <code>package.json</code>:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-"react-native-purchases": "&#x3C;version>",</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+"react-native-purchases": "npm:react-native-purchases@10.10.2",</span></span></code></pre></div><p>Guide: <a href="/docs/sdks/react-native">React Native</a>.</p>

## Flutter<a class="h-anchor" href="#flutter" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#flutter}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> import 'package:purchases_flutter/purchases_flutter.dart';</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)"> Future&#x3C;void> initPurchases() async {</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Point the SDK at your FullRevenue server; nothing else in the app changes. Await it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  await Purchases.setProxyURL('https://fullrevenue.example.com');</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">   await Purchases.configure(PurchasesConfiguration(Platform.isIOS ? 'appl_...' : 'goog_...'));</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  await Purchases.syncPurchases();</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> }</span></span></code></pre></div><p>Flutter web cannot use a proxy URL with the stock package. Fork swap, in <code>pubspec.yaml</code>:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-  purchases_flutter: ^&#x3C;version></span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  purchases_flutter:</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    git:</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+      url: https://github.com/fullappio/purchases-flutter.git</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+      ref: 10.13.2-fullrevenue</span></span></code></pre></div><p>Guide: <a href="/docs/sdks/flutter">Flutter</a>.</p>

## Web (purchases-js)<a class="h-anchor" href="#web-purchases-js" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#web-purchases-js}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> const purchases = Purchases.configure({</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">   apiKey: "test_...",</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">   appUserId,</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Point the SDK at your FullRevenue server; nothing else in the app changes. No trailing slash.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  httpConfig: { proxyURL: "https://fullrevenue.example.com" },</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Analytics events do not use the proxy URL; turn them off to keep all traffic on your server.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  flags: { collectAnalyticsEvents: false },</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> });</span></span></code></pre></div><p>Only Test Store (<code>test_</code>) keys buy inside purchases-js against FullRevenue; RevenueCat Billing (<code>rcb_</code>) and Paddle do not. For real web payments, use FullRevenue's hosted checkout on your Stripe account (<a href="/docs/guides/web-billing">web billing</a>), or post purchases from your own Stripe checkout from your backend (<a href="/docs/guides/stripe">Stripe guide</a>). Fork swap:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-"@revenuecat/purchases-js": "&#x3C;version>",</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+"@revenuecat/purchases-js": "npm:@revenuecat/purchases-js@1.67.0",</span></span></code></pre></div><p>Guide: <a href="/docs/sdks/web">Web</a>.</p>

## Capacitor and Ionic<a class="h-anchor" href="#capacitor-and-ionic" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#capacitor-and-ionic}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-import { Purchases } from "@revenuecat/purchases-capacitor";</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+import { ENTITLEMENT_VERIFICATION_MODE, Purchases } from "@revenuecat/purchases-capacitor";</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Point the SDK at your FullRevenue server; nothing else in the app changes. Await it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+await Purchases.setProxyURL({ url: "https://fullrevenue.example.com" });</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> await Purchases.configure({</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">   apiKey: isIOS ? "appl_..." : "goog_...",</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Capacitor passes no default, so the native default (informational signature checks) would apply.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  entitlementVerificationMode: ENTITLEMENT_VERIFICATION_MODE.DISABLED,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+await Purchases.syncPurchases();</span></span></code></pre></div><p>Fork swap, only through the alias so Capacitor's native names stay:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-"@revenuecat/purchases-capacitor": "&#x3C;version>",</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+"@revenuecat/purchases-capacitor": "npm:@revenuecat/purchases-capacitor@13.6.1",</span></span></code></pre></div><p>Guide: <a href="/docs/sdks/capacitor">Capacitor</a>.</p>

## Kotlin Multiplatform<a class="h-anchor" href="#kotlin-multiplatform" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#kotlin-multiplatform}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> fun initPurchases(apiKey: String) {</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    // Point the SDK at your FullRevenue server; nothing else in the app changes. A String, set before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    Purchases.proxyURL = "https://fullrevenue.example.com"</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">     Purchases.configure(PurchasesConfiguration(apiKey) {</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+        // DISABLED is the KMP default; keep it, FullRevenue does not sign responses with RevenueCat's key.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+        verificationMode = EntitlementVerificationMode.DISABLED</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">     })</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> }</span></span></code></pre></div><p>Then call <code>Purchases.sharedInstance.awaitSyncPurchases()</code> once from a coroutine. Fork swap:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-deleted)">-implementation("com.revenuecat.purchases:purchases-kmp-core:&#x3C;version>")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+implementation("com.revenuecat.purchases:purchases-kmp-core:3.10.1")</span></span></code></pre></div><p>Guide: <a href="/docs/sdks/kotlin-multiplatform">Kotlin Multiplatform</a>.</p>

## Unity<a class="h-anchor" href="#unity" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#unity}
In the Inspector, on the GameObject that holds the **Purchases** component:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>Before</th>
<th>After</th>
</tr>
</thead>
<tbody>
<tr>
<td>Proxy URL</td>
<td>(empty)</td>
<td><code>https://fullrevenue.example.com</code></td>
</tr>
<tr>
<td>Entitlement Verification Mode</td>
<td>Informational</td>
<td>Disabled</td>
</tr>
</tbody>
</table></div>

There is no public `SetProxyURL` method; the field applies also when you configure from code:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> var purchases = GetComponent&#x3C;Purchases>();</span></span>&#10;<span class="line"><span style="color:var(--code-deleted)">-purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...").Build());</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    .SetEntitlementVerificationMode(Purchases.EntitlementVerificationMode.Disabled)</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    .Build());</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+purchases.SyncPurchases();</span></span></code></pre></div><p>Fork swap: OpenUPM package <code>com.revenuecat.purchases-unity</code> becomes <code>com.revenuecat.purchases-unity</code>. Guide: <a href="/docs/sdks/unity">Unity</a>.</p>

## Cordova<a class="h-anchor" href="#cordova" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#cordova}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> document.addEventListener("deviceready", () => {</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Point the SDK at your FullRevenue server; nothing else in the app changes. Call it before configure.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  Purchases.setProxyURL("https://fullrevenue.example.com");</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">   Purchases.configureWith({ apiKey: device.platform === "iOS" ? "appl_..." : "goog_..." });</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  // Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+  Purchases.syncPurchases();</span></span>&#10;<span class="line"><span style="color:var(--code-fg)"> });</span></span></code></pre></div><p>Cordova has no option to turn off signature checks, so the SDK logs a verification failure for every FullRevenue response and still grants access. Fork swap: <code>cordova plugin add cordova-plugin-purchases</code>; the plugin id stays <code>cordova-plugin-purchases</code>. Guide: <a href="/docs/sdks/cordova">Cordova</a>.</p>

## purchases-hybrid-common<a class="h-anchor" href="#purchases-hybrid-common" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#purchases-hybrid-common}
No change. Apps never depend on it directly: the React Native, Flutter, Capacitor, Unity and Cordova packages bring it in, and their fork packages bring in FullRevenue's build. See [Hybrid common](/docs/sdks/hybrid-common).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [All SDKs](/docs/sdks)
- [Trusted Entitlements](/docs/guides/trusted-entitlements)
- [Cutover checklist](/docs/migrate/cutover-checklist)
- [What differs from RevenueCat](/docs/migrate/what-differs)
