+++
title = "Why in-app products fail to load on iOS and Android | FullRevenue Blog"
description = "StoreKit returns no products, Play Billing returns unfetched products, or offerings come back empty. The causes on each store, in order, and how to find yours."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "in-app-products-not-loading"
path = "/blog/in-app-products-not-loading"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Why in-app products fail to load on iOS and Android {#why-in-app-products-fail-to-load-on-ios-and-android}

When your paywall shows no prices, the store almost never says why. On iOS, StoreKit's `Product.products(for:)` silently leaves out every product ID it cannot find and returns an empty array ([Apple](https://developer.apple.com/documentation/storekit/product/products(for:))). On Android, Google Play Billing returns the missing IDs in an `unfetchedProductList` with a status code ([Google](https://developer.android.com/google/play/billing/integrate)). The cause is nearly always setup, not code: an unsigned agreement, a product that is not ready, a bundle ID or package name that does not match, or a test device that is not signed in as a tester.

This post lists the causes on each store in the order worth checking, shows a few lines of Swift and Kotlin that tell you which product failed, and explains what "empty offerings" means when you use a backend such as FullRevenue or RevenueCat. Every fact about Apple, Google and RevenueCat links its source and was checked on November 2, 2026.

![A checklist for each store: on iOS the agreement, product status, bundle ID and test account; on Android the testing track, tester account, package name and active product](/blog/assets/in-app-products-not-loading/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Find out which IDs failed first.** Print the IDs you asked for next to the IDs that came back. On Android, print each unfetched product's status code.
- **iOS, most common causes:** the Paid Apps Agreement is not signed ([Apple](https://developer.apple.com/help/app-store-connect/manage-agreements/sign-and-update-agreements)), the product is missing metadata, the bundle ID does not match, or the device is not using a sandbox account.
- **Android, most common causes:** the app was never uploaded to a testing track, the Google account is not a license tester, the package name does not match, or the product is not active ([Google](https://developer.android.com/google/play/billing/test)).
- **New products take time.** Apple says metadata changes can take up to one hour to reach the sandbox ([Apple](https://developer.apple.com/documentation/storekit/testing-win-back-offers-in-the-sandbox-environment)), and Google lists a product that is "just created but not fully propagated yet" as a cause of `PRODUCT_NOT_FOUND` ([Google](https://developer.android.com/reference/com/android/billingclient/api/UnfetchedProduct.StatusCode)).
- **"Empty offerings" is a different problem.** Your backend sent a list of product IDs and the store could not load them, or your backend sent no list at all. Check both.

## Step 1: find out which product failed<a class="h-anchor" href="#step-1-find-out-which-product-failed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-find-out-which-product-failed}

Before you change any settings, log exactly what the store returned. This turns "nothing loads" into one or two product IDs with a reason.

On iOS with StoreKit 2:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> StoreKit</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> wanted: </span><span style="color:var(--code-type)">Set</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">></span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro_annual</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">credits_100</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">]</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">func</span><span style="color:var(--code-function)"> checkProducts</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    do</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        let</span><span style="color:var(--code-fg)"> products </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Product.</span><span style="color:var(--code-function)">products</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">for</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> wanted</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        let</span><span style="color:var(--code-fg)"> found </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-type)"> Set</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">products.</span><span style="color:var(--code-function)">map</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">\.id</span><span style="color:var(--code-punct)">))</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        print</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Found:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, found.</span><span style="color:var(--code-function)">sorted</span><span style="color:var(--code-punct)">())</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        print</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Missing:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, wanted.</span><span style="color:var(--code-function)">subtracting</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">found</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">sorted</span><span style="color:var(--code-punct)">())</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // A thrown error is a system problem (network, StoreKit), not a missing product.</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        print</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">StoreKit error:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, error</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

An empty "Missing" list with no paywall means your UI code has the bug. A full "Missing" list means the store cannot see any of your products, which points to an account-level cause such as the agreement or the bundle ID. A partial list points to those products' own setup.

On Android with Google Play Billing Library 8:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> params </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> QueryProductDetailsParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setProductList</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-function)">listOf</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        QueryProductDetailsParams.Product.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            .</span><span style="color:var(--code-function)">setProductId</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"pro"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            .</span><span style="color:var(--code-function)">setProductType</span><span style="color:var(--code-fg)">(BillingClient.ProductType.SUBS)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    ))</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)">billingClient.</span><span style="color:var(--code-function)">queryProductDetailsAsync</span><span style="color:var(--code-fg)">(params) { billingResult, result </span><span style="color:var(--code-keyword)">-></span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    Log.</span><span style="color:var(--code-function)">d</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"IAP"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-string)">"response=</span><span style="color:var(--code-punct)">${</span><span style="color:var(--code-string)">billingResult.responseCode</span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-string)">"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    result.productDetailsList.</span><span style="color:var(--code-function)">forEach</span><span style="color:var(--code-fg)"> { Log.</span><span style="color:var(--code-function)">d</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"IAP"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-string)">"found </span><span style="color:var(--code-punct)">${</span><span style="color:var(--code-string)">it.productId</span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-string)">"</span><span style="color:var(--code-fg)">) }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    result.unfetchedProductList.</span><span style="color:var(--code-function)">forEach</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // 2 = INVALID_PRODUCT_ID_FORMAT, 3 = PRODUCT_NOT_FOUND, 4 = NO_ELIGIBLE_OFFER</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        Log.</span><span style="color:var(--code-function)">d</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"IAP"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-string)">"missing </span><span style="color:var(--code-punct)">${</span><span style="color:var(--code-string)">it.productId</span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-string)"> status=</span><span style="color:var(--code-punct)">${</span><span style="color:var(--code-string)">it.statusCode</span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-string)">"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

Google documents four status codes ([Google](https://developer.android.com/reference/com/android/billingclient/api/UnfetchedProduct.StatusCode)):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Status code</th>
<th>Meaning</th>
<th>What to check</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>INVALID_PRODUCT_ID_FORMAT</code> (2)</td>
<td>The ID breaks Play's format rules</td>
<td>IDs must start with a number or lowercase letter (<a href="https://support.google.com/googleplay/android-developer/answer/1153481?hl=en">Google</a>)</td>
</tr>
<tr>
<td><code>PRODUCT_NOT_FOUND</code> (3)</td>
<td>No product with this ID and type</td>
<td>Typos, the wrong product type (<code>SUBS</code> against <code>INAPP</code>), a deleted product, or a product created minutes ago</td>
</tr>
<tr>
<td><code>NO_ELIGIBLE_OFFER</code> (4)</td>
<td>The product exists but has nothing to buy</td>
<td>A subscription with no active base plan, or a one-time product with no purchase option</td>
</tr>
<tr>
<td><code>UNKNOWN</code> (0)</td>
<td>Anything else</td>
<td>Retry, then check the Play Store app and the tester account</td>
</tr>
</tbody>
</table></div>

If your app is older and still on Billing Library 7 or earlier, our [Billing Library 8 migration post](/blog/google-play-billing-library-8-migration) covers the change to `queryProductDetailsAsync` and the deadline.

## iOS: the causes, in the order to check<a class="h-anchor" href="#ios-the-causes-in-the-order-to-check" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#ios-the-causes-in-the-order-to-check}

Work down this table. The first rows block every product at once, so check them first when nothing loads.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Check</th>
<th>Why it matters</th>
<th>Where to look</th>
</tr>
</thead>
<tbody>
<tr>
<td>The Paid Apps Agreement is signed and active</td>
<td>Apple says the Account Holder must sign it "to sell your apps on the App Store or offer In-App Purchases" (<a href="https://developer.apple.com/help/app-store-connect/manage-agreements/sign-and-update-agreements">Apple</a>)</td>
<td>App Store Connect, Business</td>
</tr>
<tr>
<td>Tax and banking are complete</td>
<td>An update to tax or banking information can create a new agreement to accept (<a href="https://developer.apple.com/help/app-store-connect/manage-agreements/sign-and-update-agreements">Apple</a>)</td>
<td>App Store Connect, Business</td>
</tr>
<tr>
<td>The bundle ID in Xcode matches the app in App Store Connect</td>
<td>Products belong to one app record</td>
<td>Xcode target, Signing &amp; Capabilities</td>
</tr>
<tr>
<td>The product ID matches exactly</td>
<td>IDs are case sensitive, and StoreKit drops IDs it cannot find without an error (<a href="https://developer.apple.com/documentation/storekit/product/products(for:)">Apple</a>)</td>
<td>App Store Connect, the product page</td>
</tr>
<tr>
<td>The product has all its metadata</td>
<td>A product missing its display name, price or review screenshot is not ready</td>
<td>App Store Connect, the product's status</td>
</tr>
<tr>
<td>The device uses a sandbox account</td>
<td>Development builds buy with a Sandbox Apple Account, set under Settings, Developer (<a href="https://developer.apple.com/documentation/storekit/testing-win-back-offers-in-the-sandbox-environment">Apple</a>)</td>
<td>The test device</td>
</tr>
<tr>
<td>The Xcode scheme does not point at a StoreKit configuration file when you mean to test the sandbox</td>
<td>When the configuration file is active, StoreKit uses its local data instead of App Store Connect (<a href="https://developer.apple.com/documentation/xcode/setting-up-storekit-testing-in-xcode">Apple</a>)</td>
<td>Xcode, Edit Scheme, Run, Options</td>
</tr>
<tr>
<td>You waited after a change</td>
<td>Metadata changes can take up to one hour to appear in the sandbox (<a href="https://developer.apple.com/documentation/storekit/testing-win-back-offers-in-the-sandbox-environment">Apple</a>)</td>
<td>A clock</td>
</tr>
</tbody>
</table></div>

Two more rules catch people at release time, not during testing:

- **The first in-app purchase of each type ships with an app version.** Apple says the first consumable, non-consumable, auto-renewable subscription and non-renewing subscription "must be submitted with a new app version" ([Apple](https://developer.apple.com/help/app-store-connect/manage-submissions-to-app-review/submit-an-in-app-purchase)). If you submit the app without its subscription attached, the live app will find no products.
- **Simulators and StoreKit testing.** The simulator can load products from a StoreKit configuration file, which is the fastest way to build a paywall. To test against App Store Connect, use a real device with a sandbox account, or TestFlight. Our [testing guide](/blog/sandbox-testing-in-app-purchases) walks through each environment.

## Android: the causes, in the order to check<a class="h-anchor" href="#android-the-causes-in-the-order-to-check" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#android-the-causes-in-the-order-to-check}

Google Play blocks the billing library for apps that are not signed and uploaded to Play, unless the Google account on the device is a license tester ([Google](https://developer.android.com/google/play/billing/test)). That one rule explains most "nothing loads" reports on Android.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Check</th>
<th>Why it matters</th>
<th>Where to look</th>
</tr>
</thead>
<tbody>
<tr>
<td>A build has been uploaded to a testing track</td>
<td>Products need an app on Play; after you publish to a test track "it can take a few hours for the app to be available for testers" (<a href="https://developer.android.com/google/play/billing/test">Google</a>)</td>
<td>Play Console, Testing</td>
</tr>
<tr>
<td>The Google account on the device is a license tester</td>
<td>License testers can run debug and sideloaded builds and buy with test cards (<a href="https://developer.android.com/google/play/billing/test">Google</a>)</td>
<td>Play Console, Settings, License testing</td>
</tr>
<tr>
<td>The tester opted in to the test</td>
<td>Testers on a track must accept the opt-in link (<a href="https://developer.android.com/google/play/billing/test">Google</a>)</td>
<td>The test's opt-in URL</td>
</tr>
<tr>
<td>The package name matches</td>
<td>Google says the package name "must match that of the app that is configured for Google Play" (<a href="https://developer.android.com/google/play/billing/test">Google</a>)</td>
<td><code>applicationId</code> in Gradle</td>
</tr>
<tr>
<td>The app declares the billing permission</td>
<td>Play requires <code>com.android.vending.BILLING</code> in the manifest (<a href="https://support.google.com/googleplay/android-developer/answer/1153481?hl=en">Google</a>)</td>
<td>The merged manifest (the billing library adds it)</td>
</tr>
<tr>
<td>The product is active, and a subscription has an active base plan</td>
<td>Inactive products cannot be bought, and a subscription without a base plan returns <code>NO_ELIGIBLE_OFFER</code></td>
<td>Play Console, Monetize</td>
</tr>
<tr>
<td>The device has the current Play Store app and the right account</td>
<td>If several accounts are on the device, the purchase uses the one that downloaded the app (<a href="https://developer.android.com/google/play/billing/test">Google</a>)</td>
<td>The test device</td>
</tr>
</tbody>
</table></div>

An emulator works if it has the Play Store app and a signed-in tester account. An emulator image without Google Play cannot load products at all.

## When the store works but offerings are empty<a class="h-anchor" href="#when-the-store-works-but-offerings-are-empty" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-the-store-works-but-offerings-are-empty}

Most apps do not hard-code product IDs. They ask a backend which products to show, then ask the store for prices. With the RevenueCat SDK, that backend is RevenueCat or a compatible server such as FullRevenue, and the call is `getOfferings()`. An empty result can fail at either step:

1. **The backend sent no products.** No offering is marked current, or the current offering's packages hold products for a different app. The store is never asked.
2. **The store could not load the products the backend named.** Every cause in the two tables above applies. RevenueCat's SDK then logs that none of the products registered in its dashboard could be fetched from the store, and its guide lists the same store-side causes ([RevenueCat](https://www.revenuecat.com/docs/offerings/troubleshooting-offerings)).

To tell the two apart, turn on the SDK's debug logs and look at the offerings response before the store request. If the response has packages with `platform_product_identifier` values, the backend did its part, and the problem is in App Store Connect or Play Console. If the response has no current offering, fix the backend first.

Two more backend mistakes look like store problems:

- **The wrong API key for the platform.** Each app (iOS, Android, web) has its own public key. An Android build with the iOS key asks for the iOS products.
- **Google Play IDs in the wrong form.** A Play subscription is a product with base plans. Backends usually store it as `subscription_id:base_plan_id`, such as `pro:monthly`, and a bare `pro` may not match the package you meant.

## How FullRevenue helps you find the cause<a class="h-anchor" href="#how-fullrevenue-helps-you-find-the-cause" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-fullrevenue-helps-you-find-the-cause}

FullRevenue is an open-source backend for in-app purchases that works with the RevenueCat SDK. Three parts of it shorten this hunt.

- **The offerings response is easy to inspect.** `GET /v1/subscribers/{app_user_id}/offerings` returns only the packages whose products belong to the calling app, so you can see exactly what the SDK will ask the store for ([Offerings and packages](/docs/concepts/offerings-and-packages)). The [troubleshooting page](/docs/help/troubleshooting#sdk) lists "Offerings are empty" with its two causes and fixes.
- **The Test Store needs no store account.** A Test Store app with a `test_` key loads products from FullRevenue and buys them through the SDK's test dialog, so you can build and test the paywall before the agreement, the products or the testing track are ready ([Test Store](/docs/guides/test-store)).
- **Import products from the stores.** **Import products** reads your products from App Store Connect and Google Play with the app's credentials, so the IDs in your offerings are the store's own, with no typing ([Import products](/docs/guides/import-products)).

New apps install the [FullRevenue SDK](/docs/sdks). Its code says `import RevenueCat` because it is built from RevenueCat's MIT-licensed SDK, and it needs no RevenueCat account. The [quickstart](/docs/getting-started/quickstart) gets a first test purchase working in a few minutes.

**Switching from RevenueCat? Keep your SDK and change one line.** An app that ships the RevenueCat SDK can point its proxy URL at FullRevenue and keep its code, offerings and customers. See the [migration guide](https://up.vocostar.com/migrate-from-revenuecat), the [FullRevenue vs RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and the [RevenueCat fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month. See [pricing](https://up.vocostar.com/pricing).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Why does StoreKit return an empty products array?<a class="h-anchor" href="#why-does-storekit-return-an-empty-products-array" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-does-storekit-return-an-empty-products-array}

StoreKit leaves out every product ID the App Store cannot find, and only throws for system errors ([Apple](https://developer.apple.com/documentation/storekit/product/products(for:))). When every ID is missing, check the Paid Apps Agreement, the bundle ID and the sandbox account first. When only some are missing, check those products' IDs and metadata.

### Why are my products not found on Google Play?<a class="h-anchor" href="#why-are-my-products-not-found-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-are-my-products-not-found-on-google-play}

Usually because the app has not been uploaded to a testing track, or the account on the device is not a license tester ([Google](https://developer.android.com/google/play/billing/test)). Log each unfetched product's status code: `PRODUCT_NOT_FOUND` points to the ID, type or a brand-new product, and `NO_ELIGIBLE_OFFER` points to a missing base plan.

### Do I need to sign the Paid Apps Agreement to test in the sandbox?<a class="h-anchor" href="#do-i-need-to-sign-the-paid-apps-agreement-to-test-in-the-sandbox" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-to-sign-the-paid-apps-agreement-to-test-in-the-sandbox}

Apple says the Account Holder must sign the Paid Apps Agreement to offer in-app purchases ([Apple](https://developer.apple.com/help/app-store-connect/manage-agreements/sign-and-update-agreements)). Sign it before you test against App Store Connect. A StoreKit configuration file in Xcode, or FullRevenue's Test Store, lets you build the paywall before then.

### How long do new in-app products take to appear?<a class="h-anchor" href="#how-long-do-new-in-app-products-take-to-appear" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-long-do-new-in-app-products-take-to-appear}

Apple says metadata changes can take up to one hour to reach the sandbox ([Apple](https://developer.apple.com/documentation/storekit/testing-win-back-offers-in-the-sandbox-environment)). Google says a newly created product may not be fully propagated yet, and a new testing track can take a few hours to reach testers ([Google](https://developer.android.com/google/play/billing/test)).

### Why are my RevenueCat offerings empty?<a class="h-anchor" href="#why-are-my-revenuecat-offerings-empty" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-are-my-revenuecat-offerings-empty}

Either the backend has no current offering with products for this app, or the store could not load the products the backend named. Debug logs show which. RevenueCat's own guide lists the store-side causes ([RevenueCat](https://www.revenuecat.com/docs/offerings/troubleshooting-offerings)), and they match the tables above.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
