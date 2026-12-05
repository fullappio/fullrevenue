+++
title = "react-native-iap vs expo-iap vs react-native-purchases: which to use"
description = "react-native-iap and expo-iap talk to the stores and leave verification to a server you pick."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "react-native-iap-vs-expo-iap-vs-react-native-purchases"
path = "/blog/react-native-iap-vs-expo-iap-vs-react-native-purchases"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# react-native-iap vs expo-iap vs react-native-purchases: which to use {#react-native-iap-vs-expo-iap-vs-react-native-purchases-which-to-use}

Use `expo-iap` in an Expo app, or `react-native-iap` in a bare React Native app, when you will run your own server to verify purchases. Use `react-native-purchases` when you want a backend to verify purchases and track subscriptions for you. The first two come from the same OpenIAP project. `react-native-purchases` is RevenueCat's MIT-licensed SDK. It sends every purchase to a backend, which can be RevenueCat or an open-source server such as FullRevenue, and tells your app if the user is Pro on iOS and Android.

This post compares the three packages with code, cost and fit. Every fact about the packages, Expo, Google and RevenueCat links its source and was checked in October 2026.

![Three columns: react-native-iap and expo-iap leave verification and renewals to your own server, while react-native-purchases sends purchases to a backend that handles them](/blog/assets/react-native-iap-vs-expo-iap-vs-react-native-purchases/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **`react-native-iap`** is version 16.7.2, MIT, built on Nitro Modules ([npm](https://www.npmjs.com/package/react-native-iap)). It targets bare React Native 0.79 or later, and its docs say Expo support ended in v15.0.0 ([OpenIAP](https://openiap.dev/docs/setup/react-native)).
- **`expo-iap`** is version 5.8.2, MIT, an Expo Module from the same team ([npm](https://www.npmjs.com/package/expo-iap)). It is the one the OpenIAP docs tell Expo users to install.
- **`react-native-purchases`** is version 10.11.0, MIT, published by RevenueCat ([npm](https://www.npmjs.com/package/react-native-purchases)). It needs a backend that speaks RevenueCat's API.
- **Pick an OpenIAP package** if you already run a backend or must not depend on any vendor.
- **Pick `react-native-purchases`** if you want entitlements, webhooks and charts without writing store server code.
- **Cost:** the OpenIAP packages cost your engineering time. `react-native-purchases` with RevenueCat is free up to $2,500 in monthly tracked revenue, then 1% ([RevenueCat](https://www.revenuecat.com/pricing/)). With FullRevenue Cloud Pro it costs $0 until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month.

## Is react-native-iap still maintained?<a class="h-anchor" href="#is-react-native-iap-still-maintained" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-react-native-iap-still-maintained}

Yes, but it moved. The old `hyochan/react-native-iap` repository is archived, and its notice says the package "is now developed in the monorepo" at `hyodotdev/openiap` ([GitHub](https://github.com/hyochan/react-native-iap)). `expo-iap` lives in the same monorepo, and its README says it "has been migrated from react-native-iap" as an Expo Module ([GitHub](https://github.com/hyodotdev/openiap/tree/main/libraries/expo-iap)).

The `react-native-iap` README says "Use `expo-iap` for Expo projects" ([GitHub](https://github.com/hyodotdev/openiap/tree/main/libraries/react-native-iap)). It also needs `react-native-nitro-modules` installed next to it.

## What does each package do?<a class="h-anchor" href="#what-does-each-package-do" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-each-package-do}

The two OpenIAP packages are thin layers over StoreKit 2 and Google Play Billing. `react-native-purchases` wraps the same store libraries and adds a client for a backend.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th><code>react-native-iap</code></th>
<th><code>expo-iap</code></th>
<th><code>react-native-purchases</code></th>
</tr>
</thead>
<tbody>
<tr>
<td>Publisher and license</td>
<td>OpenIAP, MIT</td>
<td>OpenIAP, MIT</td>
<td>RevenueCat, MIT</td>
</tr>
<tr>
<td>Project type</td>
<td>Bare React Native 0.79+</td>
<td>Expo</td>
<td>Bare React Native or Expo</td>
</tr>
<tr>
<td>Verify a purchase</td>
<td>Your server or IAPKit</td>
<td>Your server or IAPKit</td>
<td>The backend</td>
</tr>
<tr>
<td>Acknowledge Google purchases within 3 days</td>
<td>Your code calls <code>finishTransaction</code></td>
<td>Your code calls <code>finishTransaction</code></td>
<td>The backend</td>
</tr>
<tr>
<td>Renewals, refunds and billing failures</td>
<td>Your server</td>
<td>Your server</td>
<td>The backend</td>
</tr>
<tr>
<td>One entitlement across iOS and Android</td>
<td>Your server and database</td>
<td>Your server and database</td>
<td>Built in (<code>entitlements.active</code>)</td>
</tr>
</tbody>
</table></div>

IAPKit is the OpenIAP team's own verifier, described as "open-source (MIT) purchase validation and entitlement infrastructure" ([OpenIAP](https://openiap.dev/docs/features/validation)). So the OpenIAP path still expects a server.

## Which ones work in Expo Go?<a class="h-anchor" href="#which-ones-work-in-expo-go" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-ones-work-in-expo-go}

None of them makes a real purchase in Expo Go. Expo describes a development build as "your own version of Expo Go where you are free to use any native libraries" ([Expo](https://docs.expo.dev/develop/development-builds/introduction/)), and every package here has native code.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Expo Go</th>
<th>Development build</th>
<th>Bare React Native</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>react-native-iap</code></td>
<td>No</td>
<td>Use <code>expo-iap</code> instead</td>
<td>Yes</td>
</tr>
<tr>
<td><code>expo-iap</code></td>
<td>No</td>
<td>Yes</td>
<td>Yes, with the <code>expo</code> package</td>
</tr>
<tr>
<td><code>react-native-purchases</code></td>
<td>Mock calls only</td>
<td>Yes</td>
<td>Yes</td>
</tr>
</tbody>
</table></div>

The `expo-iap` guide says its native modules "are not available in Expo Go" ([OpenIAP](https://openiap.dev/docs/setup/expo)). In Expo Go, `react-native-purchases` "replaces native calls with JavaScript-level mock APIs", so you can build a paywall, but real purchases need a development build ([RevenueCat](https://www.revenuecat.com/docs/getting-started/installation/expo)). Against FullRevenue, Expo Go and the web also accept a Test Store (`test_`) key ([React Native docs](/docs/sdks/react-native)).

Our [Expo tutorial](/blog/react-native-expo-subscriptions-tutorial) walks through the development build.

## The same purchase, side by side<a class="h-anchor" href="#the-same-purchase-side-by-side" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-same-purchase-side-by-side}

### With expo-iap<a class="h-anchor" href="#with-expo-iap" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#with-expo-iap}

`react-native-iap` code is almost the same.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TSX</span><button type="button" class="copy" aria-label="Copy TSX code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="tsx"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> useEffect </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">react</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> useIAP</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> finishTransaction</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> ErrorCode </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">expo-iap</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> usePro</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> connected</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> subscriptions</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> fetchProducts</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> requestPurchase</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> restorePurchases </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-function)"> useIAP</span><span style="color:var(--code-punct)">({</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    onPurchaseSuccess</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">purchase</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> =></span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">      // Your server checks the token with Apple or Google.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      const</span><span style="color:var(--code-fg)"> ok </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> myServer</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">verify</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">purchase</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">productId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> purchase</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">purchaseToken</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">ok</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-function)"> setPro</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-constant)">true</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">      // Within 3 days on Android, or Google refunds it.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      await</span><span style="color:var(--code-function)"> finishTransaction</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-fg)"> purchase</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-property)"> isConsumable</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    },</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    onPurchaseError</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">error</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> =></span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">error</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">code</span><span style="color:var(--code-punct)"> !==</span><span style="color:var(--code-fg)"> ErrorCode</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">UserCancelled</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-fg)"> console</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">warn</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">error</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">message</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  });</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-function)">  useEffect</span><span style="color:var(--code-punct)">(()</span><span style="color:var(--code-keyword)"> =></span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">connected</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-function)"> fetchProducts</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-property)"> skus</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-property)"> type</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">subs</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  },</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-fg)">connected</span><span style="color:var(--code-punct)">]);</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-function)"> buyPro</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> ()</span><span style="color:var(--code-keyword)"> =></span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    const</span><span style="color:var(--code-fg)"> sub </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> subscriptions</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">find</span><span style="color:var(--code-punct)">((</span><span style="color:var(--code-fg)">s</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> =></span><span style="color:var(--code-fg)"> s</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)"> ===</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-punct)"> (!</span><span style="color:var(--code-fg)">sub</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // Android needs an offer token from the product. The result arrives in onPurchaseSuccess.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    const</span><span style="color:var(--code-fg)"> offerToken </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> sub</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">subscriptionOffers</span><span style="color:var(--code-punct)">?.[</span><span style="color:var(--code-constant)">0</span><span style="color:var(--code-punct)">]?.</span><span style="color:var(--code-property)">offerTokenAndroid</span><span style="color:var(--code-punct)"> ??</span><span style="color:var(--code-punct)"> ''</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    await</span><span style="color:var(--code-function)"> requestPurchase</span><span style="color:var(--code-punct)">({</span></span>&#10;<span class="line"><span style="color:var(--code-property)">      type</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">subs</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-property)">      request</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-property)">        apple</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> sku</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> sub</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-property)">        google</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> skus</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-fg)">sub</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-property)"> subscriptionOffers</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [{</span><span style="color:var(--code-property)"> sku</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> sub</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> offerToken </span><span style="color:var(--code-punct)">}]</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    });</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  };</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // The Restore purchases button: restored purchases come back through the same flow.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> buyPro</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-property)"> restore</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> restorePurchases </span><span style="color:var(--code-punct)">};</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

`myServer.verify` is the part you write. It calls each store with your keys, stores the result, and must follow renewals and refunds through store notifications. The hook also offers `hasActiveSubscriptions`, but the docs call it a device-side check that should not grant access without server validation ([OpenIAP](https://openiap.dev/docs/apis/has-active-subscriptions)).

### With react-native-purchases and FullRevenue<a class="h-anchor" href="#with-react-native-purchases-and-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#with-react-native-purchases-and-fullrevenue}

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="ts"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Installed with: npm install react-native-purchases@npm:react-native-purchases@10.10.2</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> Platform </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">react-native</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> Purchases </span><span style="color:var(--code-keyword)">from</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">react-native-purchases</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> startStore</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // FullRevenue's build of the package calls FullRevenue by default, so only the keys are needed.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-property)"> apiKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Platform</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">OS </span><span style="color:var(--code-punct)">===</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">ios</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> ?</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">appl_YourKey</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> :</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">goog_YourKey</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> buyPro</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> offerings </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">getOfferings</span><span style="color:var(--code-punct)">();</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> pkg </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">current</span><span style="color:var(--code-punct)">?.</span><span style="color:var(--code-property)">monthly</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  if</span><span style="color:var(--code-punct)"> (!</span><span style="color:var(--code-fg)">pkg</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">purchasePackage</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">pkg</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-fg)"> customerInfo</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">entitlements</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">active</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> !==</span><span style="color:var(--code-constant)"> undefined</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// The Restore purchases button</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> restore</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> info </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-punct)">();</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-fg)"> info</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">entitlements</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">active</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> !==</span><span style="color:var(--code-constant)"> undefined</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

There is no `verify` function to write. The backend verifies each purchase, acknowledges Google purchases, follows store notifications, and returns entitlements. With RevenueCat's own package, the same code talks to RevenueCat, or to FullRevenue once you add `await Purchases.setProxyURL('https://up.vocostar.com')` before `configure`.

## What goes wrong most often?<a class="h-anchor" href="#what-goes-wrong-most-often" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-goes-wrong-most-often}

**With `expo-iap` or `react-native-iap`:**

1. **Granting access without a server check.** The OpenIAP docs warn that "local StoreKit or Play Billing state alone can be bypassed" ([OpenIAP](https://openiap.dev/docs/features/validation)). Google says the same thing: send the purchase "to your secure backend" before you grant anything ([Android Developers](https://developer.android.com/google/play/billing/integrate)). Our [server-side validation guide](/blog/server-side-receipt-validation) shows how much code that step takes.
2. **Forgetting `finishTransaction`.** Google requires each purchase to be acknowledged "within three days so that the purchase isn't automatically refunded" ([Android Developers](https://developer.android.com/google/play/billing/integrate)). In the OpenIAP packages, `finishTransaction` does that ([OpenIAP](https://openiap.dev/docs/setup/expo)).
3. **Treating restore as a server sync.** `restorePurchases` refreshes purchases on the device, not on your server ([OpenIAP](https://openiap.dev/docs/apis/restore-purchases)). See [restore purchases on iOS and Android](/blog/restore-purchases-ios-android).

**With `react-native-purchases` against FullRevenue, from our [React Native docs](/docs/sdks/react-native):**

1. **With RevenueCat's package, calling `configure` before `setProxyURL` finishes.** It returns a promise. Await it first, or the first requests go to RevenueCat.
2. **With RevenueCat's package, turning on entitlement verification.** It checks signatures against RevenueCat's key, so `ENFORCED` fails every request. The default, `DISABLED`, is correct.
3. **Shipping a Test Store key.** Native builds accept `test_` keys only in debug builds. Release builds need the `appl_` and `goog_` keys.

The first list is code you maintain. The second is setup you do once.

## What does each choice cost?<a class="h-anchor" href="#what-does-each-choice-cost" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-each-choice-cost}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Package</th>
<th>Backend</th>
<th>What you pay</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>expo-iap</code> or <code>react-native-iap</code> + your server</td>
<td>Free (MIT)</td>
<td>You build and run it</td>
<td>Engineering time, hosting and upkeep</td>
</tr>
<tr>
<td><code>react-native-purchases</code> + RevenueCat</td>
<td>Free (MIT)</td>
<td>Hosted by RevenueCat</td>
<td>Free to $2,500 in monthly tracked revenue, then 1% (<a href="https://www.revenuecat.com/pricing/">RevenueCat</a>)</td>
</tr>
<tr>
<td><code>react-native-purchases</code> + FullRevenue Cloud</td>
<td>Free (MIT)</td>
<td>Hosted by FullRevenue</td>
<td>Pro: $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month (<a href="https://up.vocostar.com/pricing">pricing</a>)</td>
</tr>
</tbody>
</table></div>

At $50,000 in monthly tracked revenue, RevenueCat's fee is $500 a month. The [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) works it out for your numbers. Our [RevenueCat pricing explainer](/blog/revenuecat-pricing-explained) shows worked bills.

RevenueCat earns part of that fee with maturity. It has a longer track record in production than FullRevenue, and that can matter more than price.

## When does each one fit?<a class="h-anchor" href="#when-does-each-one-fit" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-does-each-one-fit}

**`expo-iap` or `react-native-iap` fits when:**

- You sell on one store, or only consumables whose balance lives on your server.
- You already run a backend, and someone will own both stores' server APIs and notifications.
- Your rules forbid any purchase vendor, even a self-hosted one.

Choose `expo-iap` for an Expo app and `react-native-iap` for a bare app on React Native 0.79 or later.

**`react-native-purchases` fits when:**

- You sell subscriptions on iOS and Android and want one entitlement across them.
- You want webhooks, charts and paywalls without building them.
- You want to switch backends later without rewriting purchase code.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source server that speaks the RevenueCat SDK's API. A new app installs FullRevenue's build of `react-native-purchases` and passes its keys to `configure`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npm</span><span style="color:var(--code-string)"> install</span><span style="color:var(--code-string)"> react-native-purchases@npm:react-native-purchases@10.10.2</span></span></code></pre></div>

An app that already ships RevenueCat's package can keep it and add one `setProxyURL` line instead. Either way you get:

- Purchase verification and Google acknowledgement for the [App Store](https://up.vocostar.com/stores/app-store) and [Google Play](https://up.vocostar.com/stores/google-play).
- One entitlement across platforms, plus [webhooks](https://up.vocostar.com/features/webhooks), [charts](https://up.vocostar.com/charts/mrr) and [paywalls](https://up.vocostar.com/features/paywalls).
- Setup details on the [React Native SDK page](https://up.vocostar.com/sdks/react-native) and in the [React Native docs](/docs/sdks/react-native).

FullRevenue's build is version 10.10.2 on npm as `react-native-purchases`. The npm alias keeps every `import ... from "react-native-purchases"` as it is, and the package calls FullRevenue by default ([React Native docs](/docs/sdks/react-native)). It has passed a Test Store purchase on the web, and native builds are not verified yet. [Why we forked the RevenueCat SDKs](/blog/why-we-forked-the-revenuecat-sdks) explains the reasons.

The limits matter. A real App Store sandbox purchase has run end to end against FullRevenue (2026-10-02), but Google Play has not yet, so test each store in its [sandbox](/blog/sandbox-testing-in-app-purchases) before launch. The [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) lists the other differences.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Should I use react-native-iap or expo-iap in an Expo app?<a class="h-anchor" href="#should-i-use-react-native-iap-or-expo-iap-in-an-expo-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-use-react-native-iap-or-expo-iap-in-an-expo-app}

Use `expo-iap`. The OpenIAP docs say Expo support in `react-native-iap` ended in v15.0.0, and that `expo-iap` "provides the same API on Expo Modules" ([OpenIAP](https://openiap.dev/docs/setup/react-native)).

### Can I test in-app purchases in Expo Go?<a class="h-anchor" href="#can-i-test-in-app-purchases-in-expo-go" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-test-in-app-purchases-in-expo-go}

Not real ones. Both need a development build for real purchases (see the table above). With FullRevenue, a `test_` key lets you buy from the Test Store in Expo Go ([Test Store](/docs/guides/test-store)).

### Do I need a server with expo-iap?<a class="h-anchor" href="#do-i-need-a-server-with-expo-iap" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-server-with-expo-iap}

Yes, if you want to trust the purchase. The docs say to validate each receipt with your backend or IAPKit before you grant access ([OpenIAP](https://openiap.dev/docs/setup/expo)). Renewals and refunds also reach a server, not the app.

### Can I move from expo-iap to react-native-purchases later?<a class="h-anchor" href="#can-i-move-from-expo-iap-to-react-native-purchases-later" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-move-from-expo-iap-to-react-native-purchases-later}

Yes. Replace the purchase code, configure the backend, and call `Purchases.syncPurchases()` once on the first launch of the update so existing subscribers are recorded ([React Native docs](/docs/sdks/react-native)). Do not run both packages at once.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
