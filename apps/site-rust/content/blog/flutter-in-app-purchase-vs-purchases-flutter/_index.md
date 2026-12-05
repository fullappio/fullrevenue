+++
title = "Flutter in_app_purchase vs purchases_flutter: which to use"
description = "in_app_purchase talks to the stores and leaves verification to your own server. purchases_flutter works with a backend such as RevenueCat or FullRevenue."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "flutter-in-app-purchase-vs-purchases-flutter"
path = "/blog/flutter-in-app-purchase-vs-purchases-flutter"
active_nav = "/blog"
og_type = "article"
image = "og/blog/flutter-in-app-purchase-vs-purchases-flutter.png"
image_width = 1200
image_height = 630
image_alt = "Flutter in_app_purchase vs purchases_flutter: which to use"
modified = "2026-11-23"
+++


# Flutter in_app_purchase vs purchases_<wbr>flutter: which to use {#flutter-in_app_purchase-vs-purchases_flutter-which-to-use}

Use `in_app_purchase` when you want to own everything and are ready to build a server; use `purchases_flutter` when you want a backend to verify purchases and track subscriptions for you. `in_app_purchase` is the flutter.dev plugin. It loads products, runs the purchase and hands you the store's receipt, and the rest is your job: Google's own codelab builds a Dart server with Cloud Firestore to verify purchases and follow renewals. `purchases_flutter` is RevenueCat's MIT-licensed SDK. It sends each purchase to a backend, which can be RevenueCat or an open-source server such as FullRevenue, and gives your app one answer to "is this user Pro?" on iOS and Android.

This post compares the two packages with code side by side, shows what each costs, and says when each one fits. Every Flutter, Google and RevenueCat fact links its source and was checked in October 2026.

![Two columns: in_app_purchase leaves verification, renewals and cross-platform access to your own server, while purchases_flutter sends purchases to a backend that handles them](/blog/assets/flutter-in-app-purchase-vs-purchases-flutter/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **`in_app_purchase`** is published by flutter.dev under BSD-3-Clause, version 3.3.1, for Android, iOS and macOS ([pub.dev](https://pub.dev/packages/in_app_purchase)). It does not verify purchases for you.
- **`purchases_flutter`** is published by revenuecat.com under MIT, version 10.14.0, for iOS, Android, macOS and web ([pub.dev](https://pub.dev/packages/purchases_flutter)). It needs a backend that speaks RevenueCat's API.
- **Pick `in_app_purchase`** if you sell on one store, already run a backend, or must not depend on any vendor.
- **Pick `purchases_flutter`** if you sell subscriptions on both stores and want entitlements, webhooks and charts without writing store server code.
- **Cost:** `in_app_purchase` costs your engineering time. `purchases_flutter` with RevenueCat is free up to $2,500 in monthly tracked revenue, then 1% ([RevenueCat](https://www.revenuecat.com/pricing/)). With FullRevenue Cloud Pro it costs $0 until your apps make $10,000 a month, then 0.5% of revenue above that, never more than $999 a month.

## What does each package do?<a class="h-anchor" href="#what-does-each-package-do" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-each-package-do}

The two packages sit at different layers. `in_app_purchase` is a thin layer over StoreKit and Google Play Billing. `purchases_flutter` wraps the same store libraries and adds a client for a subscription server.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th><code>in_app_purchase</code></th>
<th><code>purchases_flutter</code></th>
</tr>
</thead>
<tbody>
<tr>
<td>Publisher and license</td>
<td>flutter.dev, BSD-3-Clause</td>
<td>revenuecat.com, MIT</td>
</tr>
<tr>
<td>Platforms</td>
<td>Android, iOS, macOS</td>
<td>iOS, Android, macOS, web</td>
</tr>
<tr>
<td>Load products and buy</td>
<td>Yes</td>
<td>Yes, through offerings and packages</td>
</tr>
<tr>
<td>Verify a purchase</td>
<td>Your server, against each store's API</td>
<td>The backend</td>
</tr>
<tr>
<td>Acknowledge Google purchases within 3 days</td>
<td>Your code calls <code>completePurchase</code></td>
<td>The backend</td>
</tr>
<tr>
<td>Renewals, refunds and billing failures</td>
<td>Your server, from store notifications</td>
<td>The backend</td>
</tr>
<tr>
<td>One entitlement across iOS and Android</td>
<td>Your server and your database</td>
<td>Built in (<code>entitlements.active</code>)</td>
</tr>
<tr>
<td>Webhooks, charts, paywalls, experiments</td>
<td>Build them</td>
<td>From the backend</td>
</tr>
</tbody>
</table></div>

The `in_app_purchase` README is clear about the split. It tells you to call `completePurchase` "after verifying the purchase receipt and the delivering the content to the user", and points to Apple's and Google's own verification guides for that step ([pub.dev](https://pub.dev/packages/in_app_purchase)). It also warns that failing to complete a purchase within 3 days "will result in a refund on Android".

## What does the server behind in_app_purchase look like?<a class="h-anchor" href="#what-does-the-server-behind-in_app_purchase-look-like" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-the-server-behind-in_app_purchase-look-like}

Google's Flutter codelab, "Adding in-app purchases to your Flutter app", builds the full setup ([Google codelab](https://codelabs.developers.google.com/codelabs/flutter-in-app-purchases)). Its parts:

1. **Sign-in** with Firebase Authentication, so each purchase belongs to a user.
2. **A Dart backend** that receives purchase tokens from the app.
3. **Verification** against the Google Play Developer API and the App Store server, with service account credentials for each store.
4. **Storage** of purchases in Cloud Firestore.
5. **Tracking** of renewals and cancellations through Google Cloud Pub/Sub and App Store notifications.

The codelab explains why: with a server, "you can securely verify transactions", and users cannot unlock premium features by changing the device clock. That is the right design. It is also a lot of work for a small team, and the work never ends: both stores change their APIs, and every new edge case, such as grace periods, refunds, upgrades or account transfers, lands on your server. Our [server-side validation guide](/blog/server-side-receipt-validation) shows how much code the verification step alone takes.

## The same purchase, side by side<a class="h-anchor" href="#the-same-purchase-side-by-side" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-same-purchase-side-by-side}

### With in_app_purchase<a class="h-anchor" href="#with-in_app_purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#with-in_app_purchase}

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Dart</span><button type="button" class="copy" aria-label="Copy Dart code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="dart"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'dart:async'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'package:in_app_purchase/in_app_purchase.dart'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">final</span><span style="color:var(--code-fg)"> iap </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-type)"> InAppPurchase</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">instance</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">late</span><span style="color:var(--code-keyword)"> final</span><span style="color:var(--code-type)"> StreamSubscription</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-type)">List</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-type)">PurchaseDetails</span><span style="color:var(--code-fg)">>> purchaseSub</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">void</span><span style="color:var(--code-function)"> startStore</span><span style="color:var(--code-fg)">() {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // Every purchase, restore and update arrives on this stream.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  purchaseSub </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> iap</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">purchaseStream</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">listen</span><span style="color:var(--code-fg)">(onPurchases)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-keyword)">void</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">buyPro</span><span style="color:var(--code-fg)">() </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // On Android, the ID is the Play subscription ID.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> response </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> iap</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">queryProductDetails</span><span style="color:var(--code-fg)">({</span><span style="color:var(--code-string)">'pro_monthly'</span><span style="color:var(--code-fg)">})</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> product </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> response</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">productDetails</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">first</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // Subscriptions are bought as non-consumables.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-fg)"> iap</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">buyNonConsumable</span><span style="color:var(--code-fg)">(purchaseParam</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-type)"> PurchaseParam</span><span style="color:var(--code-fg)">(productDetails</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> product))</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-keyword)">void</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">onPurchases</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-type)">List</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-type)">PurchaseDetails</span><span style="color:var(--code-fg)">> purchases) </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  for</span><span style="color:var(--code-fg)"> (</span><span style="color:var(--code-keyword)">final</span><span style="color:var(--code-fg)"> p </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> purchases) {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-fg)"> (p</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">status </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-type)"> PurchaseStatus</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">purchased </span><span style="color:var(--code-punct)">||</span><span style="color:var(--code-fg)"> p</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">status </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-type)"> PurchaseStatus</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">restored) {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">      // Your server checks this token with Apple or Google and records access.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      final</span><span style="color:var(--code-fg)"> ok </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> myServer</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">verify</span><span style="color:var(--code-fg)">(p</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">productID</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> p</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">verificationData</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">serverVerificationData)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      if</span><span style="color:var(--code-fg)"> (ok) </span><span style="color:var(--code-function)">setPro</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-constant)">true</span><span style="color:var(--code-fg)">)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-fg)"> (p</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">pendingCompletePurchase) {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">      await</span><span style="color:var(--code-fg)"> iap</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">completePurchase</span><span style="color:var(--code-fg)">(p)</span><span style="color:var(--code-punct)">;</span><span style="color:var(--code-comment);font-style:italic"> // Within 3 days on Android, or Google refunds it.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// The Restore purchases button: restored purchases arrive on purchaseStream.</span></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-keyword)">void</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">restore</span><span style="color:var(--code-fg)">() </span><span style="color:var(--code-punct)">=></span><span style="color:var(--code-fg)"> iap</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-fg)">()</span><span style="color:var(--code-punct)">;</span></span></code></pre></div>

`myServer.verify` is the part you write. It holds your App Store key and your Google service account, calls each store, stores the result, and must later learn about renewals and refunds from store notifications.

### With purchases_flutter and FullRevenue<a class="h-anchor" href="#with-purchases_flutter-and-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#with-purchases_flutter-and-fullrevenue}

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Dart</span><button type="button" class="copy" aria-label="Copy Dart code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="dart"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// purchases_flutter from FullRevenue's git tag 10.13.2-fullrevenue (see "Do it with FullRevenue" below)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'package:flutter/foundation.dart'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-string)"> 'package:purchases_flutter/purchases_flutter.dart'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-keyword)">void</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">startStore</span><span style="color:var(--code-fg)">() </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // FullRevenue's build of the package calls FullRevenue by default, so only the keys are needed.</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">  // kIsWeb and defaultTargetPlatform also work on Flutter web, where Platform from dart:io throws.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> apiKey </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> kIsWeb</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      ?</span><span style="color:var(--code-string)"> 'test_YourKey'</span><span style="color:var(--code-comment);font-style:italic"> // the web buys only with Test Store keys today</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      :</span><span style="color:var(--code-fg)"> defaultTargetPlatform </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-type)"> TargetPlatform</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">iOS</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">          ?</span><span style="color:var(--code-string)"> 'appl_YourKey'</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">          :</span><span style="color:var(--code-string)"> 'goog_YourKey'</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-type)">PurchasesConfiguration</span><span style="color:var(--code-fg)">(apiKey))</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-type)">bool</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">buyPro</span><span style="color:var(--code-fg)">() </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> offerings </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">getOfferings</span><span style="color:var(--code-fg)">()</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> package </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">current</span><span style="color:var(--code-punct)">?.</span><span style="color:var(--code-fg)">monthly</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  if</span><span style="color:var(--code-fg)"> (package </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-fg)">) </span><span style="color:var(--code-keyword)">return</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-type)">PurchaseParams</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">package</span><span style="color:var(--code-fg)">(package))</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-fg)"> result</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">customerInfo</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">entitlements</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">active</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">containsKey</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">'pro'</span><span style="color:var(--code-fg)">)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// The Restore purchases button</span></span>&#10;<span class="line"><span style="color:var(--code-type)">Future</span><span style="color:var(--code-fg)">&#x3C;</span><span style="color:var(--code-type)">bool</span><span style="color:var(--code-fg)">> </span><span style="color:var(--code-function)">restore</span><span style="color:var(--code-fg)">() </span><span style="color:var(--code-keyword)">async</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  final</span><span style="color:var(--code-fg)"> info </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-type)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-fg)">()</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-fg)"> info</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">entitlements</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">active</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">containsKey</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">'pro'</span><span style="color:var(--code-fg)">)</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

There is no `verify` function to write. The backend verifies the purchase with Apple or Google, acknowledges Google purchases, receives store notifications, and answers with the customer's entitlements. With RevenueCat's package from pub.dev, the same code talks to RevenueCat, or to FullRevenue on iOS and Android once you add `await Purchases.setProxyURL('https://up.vocostar.com')` before `configure`. Our [Flutter tutorial](/blog/flutter-in-app-purchases-tutorial) builds a full paywall with this package.

## What goes wrong most often?<a class="h-anchor" href="#what-goes-wrong-most-often" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-goes-wrong-most-often}

Each package has its own traps. Knowing them up front saves a rejected build or a week of support email.

**With `in_app_purchase`, from its README** ([pub.dev](https://pub.dev/packages/in_app_purchase)):

1. **Forgetting `completePurchase`.** On Android the purchase is refunded after 3 days. On iOS and macOS the purchase stays in Apple's queue, is delivered to the app again and again, and blocks the next purchase of the same product.
2. **Expecting consumables to restore.** Google Play treats a consumed product as no longer owned, so `restorePurchases` cannot bring it back. Credit balances must live on your server.
3. **Changing plans on Android.** To upgrade or downgrade a Google Play subscription, you pass a `GooglePlayPurchaseParam` with a `ChangeSubscriptionParam` to `buyNonConsumable`. Your server must then follow the old and new purchase tokens.

**With `purchases_flutter` against FullRevenue, from our [Flutter docs](/docs/sdks/flutter):**

1. **With RevenueCat's package, calling `configure` before `setProxyURL` finishes.** Await `setProxyURL` first, or the first requests go to RevenueCat.
2. **With RevenueCat's package, turning on enforced entitlement verification.** It checks signatures against RevenueCat's key, so `EntitlementVerificationMode.enforced` fails every request. The default, disabled, is correct.
3. **Shipping a Test Store key.** `test_` keys work only in debug builds. Release builds need the `appl_` and `goog_` keys.

The first list is code you maintain forever. The second list is setup you get right once.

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
<td><code>in_app_purchase</code> + your server</td>
<td>Free (BSD-3-Clause)</td>
<td>You build and run it</td>
<td>Engineering time, hosting and upkeep</td>
</tr>
<tr>
<td><code>purchases_flutter</code> + RevenueCat</td>
<td>Free (MIT)</td>
<td>Hosted by RevenueCat</td>
<td>Free to $2,500 in monthly tracked revenue, then 1% (<a href="https://www.revenuecat.com/pricing/">RevenueCat</a>)</td>
</tr>
<tr>
<td><code>purchases_flutter</code> + FullRevenue Cloud</td>
<td>Free (MIT)</td>
<td>Hosted by FullRevenue</td>
<td>Pro: $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month (<a href="https://up.vocostar.com/pricing">pricing</a>)</td>
</tr>
</tbody>
</table></div>

At $50,000 in monthly tracked revenue, RevenueCat's fee is $500 a month. The [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) works it out for your numbers, and our [RevenueCat pricing explainer](/blog/revenuecat-pricing-explained) shows worked bills.

## When does each one fit?<a class="h-anchor" href="#when-does-each-one-fit" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-does-each-one-fit}

**`in_app_purchase` fits when:**

- You sell on one store, or only consumables whose balance you already keep on your server.
- You already run a backend and have someone who will own the App Store Server API, Google's Play Developer API and both stores' notifications.
- Your rules forbid any purchase vendor, and you do not want to self-host one.

**`purchases_flutter` fits when:**

- You sell subscriptions on both iOS and Android and want one entitlement across them.
- You want webhooks, charts, paywalls or experiments without building them.
- You want to switch backends later without rewriting purchase code. The SDK talks to RevenueCat by default and to FullRevenue with `setProxyURL`.

If you already ship `in_app_purchase` and want a backend's records without rewriting your purchase flow, the RevenueCat SDK documents `syncPurchases` for that case: "Call this when using your own implementation of in-app purchases" ([pub.dev](https://pub.dev/documentation/purchases_flutter/latest/purchases_flutter/Purchases/syncPurchases.html)). Most apps do better with one purchase package, not two.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source server that speaks the RevenueCat SDK's API. A new app installs FullRevenue's build of `purchases_flutter` from its git tag and passes its keys to `configure`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">YAML</span><button type="button" class="copy" aria-label="Copy YAML code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="yaml"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># pubspec.yaml</span></span>&#10;<span class="line"><span style="color:var(--code-property)">dependencies</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  purchases_flutter</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">    git</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">      url</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-string)"> https://github.com/fullappio/purchases-flutter.git</span></span>&#10;<span class="line"><span style="color:var(--code-property)">      ref</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-string)"> 10.13.2-fullrevenue</span></span></code></pre></div>

An app that already ships RevenueCat's package can keep it on iOS and Android and add one `setProxyURL` line instead. Either way you get:

- Purchase verification and Google acknowledgement for the [App Store](https://up.vocostar.com/stores/app-store) and [Google Play](https://up.vocostar.com/stores/google-play).
- One customer and one entitlement across platforms, with your own user IDs through `logIn`.
- [Webhooks](https://up.vocostar.com/features/webhooks), [charts](https://up.vocostar.com/charts/mrr), [paywalls](https://up.vocostar.com/features/paywalls) and [experiments](https://up.vocostar.com/features/experiments).
- The [Flutter SDK page](https://up.vocostar.com/sdks/flutter) and the [Flutter docs](/docs/sdks/flutter) with every setup detail.

The limits matter. FullRevenue's build installs from git because the pub.dev name belongs to RevenueCat. Flutter web works only with FullRevenue's build, because the web plugin in RevenueCat's package ignores `setProxyURL` ([Flutter docs](/docs/sdks/flutter)). A real App Store sandbox purchase has run end to end against FullRevenue (2026-10-02), but Google Play has not yet, so test each store in its sandbox before launch. The [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) lists the other differences.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Is in_app_purchase enough for Flutter subscriptions?<a class="h-anchor" href="#is-in_app_purchase-enough-for-flutter-subscriptions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-in_app_purchase-enough-for-flutter-subscriptions}

It is enough to sell them. It is not enough to trust them: the README leaves receipt verification to you ([pub.dev](https://pub.dev/packages/in_app_purchase)), and renewals and refunds reach a server, not the app. Google's codelab adds a Dart and Firestore backend for exactly that ([Google codelab](https://codelabs.developers.google.com/codelabs/flutter-in-app-purchases)).

### Do I need a RevenueCat account to use purchases_flutter?<a class="h-anchor" href="#do-i-need-a-revenuecat-account-to-use-purchases_flutter" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-revenuecat-account-to-use-purchases_flutter}

No. The package is MIT-licensed and works with any backend that speaks RevenueCat's API. With FullRevenue you create a FullRevenue project, install FullRevenue's build of the package and pass its `appl_` and `goog_` keys to `configure`.

### Can I use in_app_purchase and purchases_flutter together?<a class="h-anchor" href="#can-i-use-in_app_purchase-and-purchases_flutter-together" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-use-in_app_purchase-and-purchases_flutter-together}

You can, but most apps should not. Both listen to the same store transactions. If you keep your own purchase code, the RevenueCat SDK's `syncPurchases` exists for that case ([pub.dev](https://pub.dev/documentation/purchases_flutter/latest/purchases_flutter/Purchases/syncPurchases.html)).

### Which package works on Flutter web?<a class="h-anchor" href="#which-package-works-on-flutter-web" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-package-works-on-flutter-web}

`purchases_flutter` lists web support ([pub.dev](https://pub.dev/packages/purchases_flutter)), and `in_app_purchase` lists Android, iOS and macOS ([pub.dev](https://pub.dev/packages/in_app_purchase)). With FullRevenue, the stock web plugin still calls RevenueCat, so use FullRevenue's fork from its git tag for Flutter web ([Flutter docs](/docs/sdks/flutter)).

### Can I move from in_app_purchase to purchases_flutter later?<a class="h-anchor" href="#can-i-move-from-in_app_purchase-to-purchases_flutter-later" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-move-from-in_app_purchase-to-purchases_flutter-later}

Yes. Replace the purchase code with `purchases_flutter`, configure the backend, and call `syncPurchases` once on the first launch of the update so existing subscribers are recorded. See [restore purchases on iOS and Android](/blog/restore-purchases-ios-android) for when to use `syncPurchases` and when to use `restorePurchases`.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
