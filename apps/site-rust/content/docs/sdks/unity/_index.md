+++
title = "How do I add in-app purchases to a Unity game with FullRevenue?"
description = "Add the FullRevenue SDK for Unity from OpenUPM, put the Purchases component on a GameObject and fill in your app's keys."
template = "doc-sdks.html"
sort_by = "none"

[extra]
section = "sdks"
slug = "unity"
path = "/docs/sdks/unity"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I add in-app purchases to a Unity game with FullRevenue? {#how-do-i-add-in-app-purchases-to-a-unity-game-with-fullrevenue}

> **FullRevenue today:** FullRevenue publishes no build of this SDK. Install the stock RevenueCat SDK, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) before `configure`, and leave entitlement verification `disabled`. Where this page names a FullRevenue fork, release or default host, it describes the former RevenueDot builds. Only Flutter has a FullRevenue SDK ([Flutter](/docs/sdks/flutter)).

Add the FullRevenue SDK for Unity from OpenUPM, put the **Purchases** component on a GameObject, and fill in your app's Apple and Google keys from FullRevenue in the Inspector. On FullRevenue Cloud nothing else is needed. A self-hosted server also goes in the component's **Proxy URL** field.

## Install the FullRevenue SDK and pass your key<a class="h-anchor" href="#install-the-fullrevenue-sdk-and-pass-your-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#install-the-fullrevenue-sdk-and-pass-your-key}
**Version 9.11.1 is on [OpenUPM](https://openupm.com/packages/com.revenuecat.purchases-unity/).** The source is [github.com/RevenueCat/purchases-unity](https://github.com/RevenueCat/purchases-unity).

Add Google's [External Dependency Manager for Unity](https://openupm.com/packages/com.google.external-dependency-manager/) (EDM4U) first, then the SDK. EDM4U downloads the native iOS and Android libraries the SDK calls. The SDK's package declares no dependencies, so it does not install EDM4U for you. RevenueCat's [Unity install guide](https://www.revenuecat.com/docs/getting-started/installation/unity) has the same step.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">openupm</span><span style="color:var(--code-string)"> add</span><span style="color:var(--code-string)"> com.google.external-dependency-manager</span></span>&#10;<span class="line"><span style="color:var(--code-function)">openupm</span><span style="color:var(--code-string)"> add</span><span style="color:var(--code-string)"> com.revenuecat.purchases-unity</span></span></code></pre></div><p>Or, without OpenUPM, import EDM4U from its <a href="https://github.com/googlesamples/unity-jar-resolver/releases">releases</a>, then open <strong>Window &gt; Package Manager &gt; + &gt; Add package from git URL</strong> and enter:</p><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>https://github.com/RevenueCat/purchases-unity.git?path=RevenueCat#9.11.1</span></span></code></pre></div><p>The paywall package (<code>RevenueCatUI</code> folder) installs from git, as upstream. EDM4U pulls the native side, FullRevenue's <a href="/docs/sdks/hybrid-common">hybrid common</a> 19.4.1: the <code>PurchasesHybridCommon</code> pod and <code>com.revenuecat.purchases:purchases-hybrid-common</code>. We have not run the package in the Unity editor yet.</p>

Then, on the GameObject with the **Purchases** component, set these Inspector fields:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Inspector field</th>
<th>FullRevenue Cloud</th>
<th>Self-hosted server</th>
</tr>
</thead>
<tbody>
<tr>
<td>Revenue Cat API Key Apple / Google</td>
<td>the <code>appl_</code> and <code>goog_</code> keys from FullRevenue</td>
<td>the same</td>
</tr>
<tr>
<td>Proxy URL (under <strong>Advanced</strong>)</td>
<td>empty</td>
<td><code>https://fullrevenue.example.com</code></td>
</tr>
<tr>
<td>Entitlement Verification Mode</td>
<td>the default</td>
<td>Disabled</td>
</tr>
</tbody>
</table></div>

- The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so the component and the C# namespace keep RevenueCat's names (`using RevenueCat;`) and your code calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account.
- **On FullRevenue Cloud** the SDK already calls `https://up.vocostar.com`, so leave **Proxy URL** empty. It trusts FullRevenue Cloud's response-signing key.
- **Self-hosting:** set **Proxy URL** to your server and **Entitlement Verification Mode** to **Disabled**. Your server signs with its own key, which this build does not trust, so the default (Informational) would log every response as a failed check. To verify against your own server, build the SDKs with your public key. See [Trusted Entitlements](/docs/guides/trusted-entitlements).
- Unity has no public `SetProxyURL` method, so the field is the only way to set the proxy. The component applies it before it configures the SDK, also when you configure from code.

**Configure from code** if you prefer (**Use Runtime Setup** checked). The Proxy URL field still applies: `Purchases.Start()` sets it before it checks that box. The field's tooltip says otherwise, but the code applies it. Your script must run after `Purchases.Start()`, which also creates the native wrapper; calling `Configure` before it throws a `NullReferenceException`. `[DefaultExecutionOrder(100)]` makes Unity call your `Start()` after it.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">C#</span><button type="button" class="copy" aria-label="Copy C# code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="csharp"><code><span class="line"><span style="color:var(--code-keyword)">using</span><span style="color:var(--code-type)"> UnityEngine</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Runs after Purchases.Start(), which creates the native wrapper and applies the Proxy URL field.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">[</span><span style="color:var(--code-type)">DefaultExecutionOrder</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-constant)">100</span><span style="color:var(--code-punct)">)]</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">[</span><span style="color:var(--code-type)">RequireComponent</span><span style="color:var(--code-punct)">(typeof(</span><span style="color:var(--code-type)">Purchases</span><span style="color:var(--code-punct)">))]</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">public</span><span style="color:var(--code-keyword)"> class</span><span style="color:var(--code-type)"> Store</span><span style="color:var(--code-punct)"> :</span><span style="color:var(--code-type)"> MonoBehaviour</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    void</span><span style="color:var(--code-function)"> Start</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Needs "Use Runtime Setup" checked on the Purchases component.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        var</span><span style="color:var(--code-fg)"> purchases </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> GetComponent</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">Purchases</span><span style="color:var(--code-punct)">>();</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">Configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">PurchasesConfiguration</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Builder</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">Init</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">            // Only when you self-host: your server signs with its own key. On FullRevenue Cloud, leave this line out.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            .</span><span style="color:var(--code-function)">SetEntitlementVerificationMode</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">EntitlementVerificationMode</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Disabled</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            .</span><span style="color:var(--code-function)">Build</span><span style="color:var(--code-punct)">());</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

## Check an entitlement and make a purchase<a class="h-anchor" href="#check-an-entitlement-and-make-a-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#check-an-entitlement-and-make-a-purchase}
Check the entitlement your app unlocks, here `pro`, then buy a package from the current offering, the set of products your paywall shows.
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">C#</span><button type="button" class="copy" aria-label="Copy C# code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="csharp"><code><span class="line"><span style="color:var(--code-keyword)">var</span><span style="color:var(--code-fg)"> purchases </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> GetComponent</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">Purchases</span><span style="color:var(--code-punct)">>();</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)">purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">GetCustomerInfo</span><span style="color:var(--code-punct)">((</span><span style="color:var(--code-fg)">customerInfo</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> error</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =></span></span>&#10;<span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">error </span><span style="color:var(--code-punct)">!=</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    bool</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> customerInfo</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Entitlements</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Active</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">ContainsKey</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">});</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)">purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">GetOfferings</span><span style="color:var(--code-punct)">((</span><span style="color:var(--code-fg)">offerings</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> error</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =></span></span>&#10;<span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">error </span><span style="color:var(--code-punct)">!=</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)"> ||</span><span style="color:var(--code-fg)"> offerings</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Current </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    var</span><span style="color:var(--code-fg)"> package </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Current</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">AvailablePackages</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-constant)">0</span><span style="color:var(--code-punct)">];</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">PurchasePackage</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">package</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=></span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">result</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">UserCancelled </span><span style="color:var(--code-punct)">||</span><span style="color:var(--code-fg)"> result</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Error </span><span style="color:var(--code-punct)">!=</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        bool</span><span style="color:var(--code-fg)"> nowPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> result</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">CustomerInfo</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Entitlements</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">Active</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">ContainsKey</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    });</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">});</span></span></code></pre></div>

## Test Store<a class="h-anchor" href="#test-store" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#test-store}
Create a `test_store` app in FullRevenue and use its `test_...` key.
- Purchases only run on an iOS or Android device or simulator. In the Unity Editor the SDK uses a no-op wrapper and makes no requests.
- Native SDKs accept `test_` keys only in debug builds.
- iOS: servers older than the 2026-09-30 fix could not serve Test Store products to the native iOS SDK. See [iOS](/docs/sdks/ios#test-store).
- Test Store prices come from each product's Test Store price. Set it in the dashboard (Product catalog, Edit product) or with `test_store_price` on `POST /v2/projects/{project_id}/products`; a product without one shows 0.

More: [Test Store](/docs/guides/test-store).

## Switching from RevenueCat? Keep your SDK and change one line<a class="h-anchor" href="#switching-from-revenuecat-keep-your-sdk-and-change-one-line" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#switching-from-revenuecat-keep-your-sdk-and-change-one-line}
A game that ships RevenueCat's Unity SDK can keep it. In the Inspector, on the GameObject with the **Purchases** component, set **Proxy URL** to FullRevenue (`https://up.vocostar.com` on FullRevenue Cloud, or your own server) and **Entitlement Verification Mode** to **Disabled**.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Inspector field</th>
<th>Before</th>
<th>After</th>
</tr>
</thead>
<tbody>
<tr>
<td>Proxy URL (under <strong>Advanced</strong>)</td>
<td>empty</td>
<td><code>https://fullrevenue.example.com</code></td>
</tr>
<tr>
<td>Entitlement Verification Mode</td>
<td>Informational</td>
<td>Disabled</td>
</tr>
<tr>
<td>Revenue Cat API Key Apple / Google</td>
<td>your RevenueCat keys</td>
<td>the <code>appl_</code> and <code>goog_</code> keys from FullRevenue, or the RevenueCat keys if the <a href="/docs/migrate/importer">importer</a> kept them</td>
</tr>
</tbody>
</table></div>

- **Turn entitlement verification off.** RevenueCat's SDK checks signatures with RevenueCat's key. The Inspector offers **Disabled** and **Informational**, and the default is Informational. It logs every FullRevenue response as a failed check but still grants access. Choose **Disabled**. See [Trusted Entitlements](/docs/guides/trusted-entitlements).
- **Or install the FullRevenue SDK in the same release.** C# namespaces and assembly names stay the same, so `using RevenueCat;` keeps working. See [Install the FullRevenue SDK](#install-the-fullrevenue-sdk-and-pass-your-key).

**Sync once** on the first launch of the update, so current subscribers keep access:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">C#</span><button type="button" class="copy" aria-label="Copy C# code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="csharp"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-function)">GetComponent</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">Purchases</span><span style="color:var(--code-punct)">>().</span><span style="color:var(--code-function)">SyncPurchases</span><span style="color:var(--code-punct)">();</span></span></code></pre></div>

If you configure from code, the whole change fits in one diff:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Diff</span><button type="button" class="copy" aria-label="Copy Diff code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="diff"><code><span class="line"><span style="color:var(--code-fg)"> var purchases = GetComponent&#x3C;Purchases>();</span></span>&#10;<span class="line"><span style="color:var(--code-deleted)">-purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...").Build());</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...")</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    .SetEntitlementVerificationMode(Purchases.EntitlementVerificationMode.Disabled)</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+    .Build());</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+// Once, after this update: send purchases made while the app talked to RevenueCat.</span></span>&#10;<span class="line"><span style="color:var(--code-inserted)">+purchases.SyncPurchases();</span></span></code></pre></div><p>The full order of steps is in <a href="/docs/migrate">Migrate from RevenueCat</a>.</p>

## Examples<a class="h-anchor" href="#examples" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#examples}
There is no Unity example yet.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [All SDKs](/docs/sdks)
- [Hybrid common](/docs/sdks/hybrid-common)
- [Trusted Entitlements](/docs/guides/trusted-entitlements)
- [Test Store](/docs/guides/test-store)
