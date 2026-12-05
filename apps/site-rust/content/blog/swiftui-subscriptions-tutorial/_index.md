+++
title = "Add subscriptions to a SwiftUI app: StoreKit 2 and FullRevenue"
description = "Add auto-renewable subscriptions to a SwiftUI app: App Store Connect setup, the FullRevenue SDK, a paywall, purchase, restore and server notifications."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "swiftui-subscriptions-tutorial"
path = "/blog/swiftui-subscriptions-tutorial"
active_nav = "/blog"
og_type = "article"
image = "og/blog/swiftui-subscriptions-tutorial.png"
image_width = 1200
image_height = 630
image_alt = "Add subscriptions to a SwiftUI app: StoreKit 2 and FullRevenue"
modified = "2026-11-23"
+++


# Add subscriptions to a SwiftUI app: StoreKit 2 and FullRevenue {#add-subscriptions-to-a-swiftui-app-storekit-2-and-fullrevenue}

To add subscriptions to a SwiftUI app, create an auto-renewable subscription in App Store Connect, add the FullRevenue SDK with Swift Package Manager, call `Purchases.configure(withAPIKey:)` with your app's key, then call `offerings()`, `purchase(package:)` and check `customerInfo.entitlements`. FullRevenue is the backend: it verifies each purchase with Apple and tells the app what the customer may use. On FullRevenue Cloud that key is the only setup, and there is no server code to write.

![Architecture: a SwiftUI app with the FullRevenue SDK talks to FullRevenue, which talks to the App Store](/blog/assets/swiftui-subscriptions-tutorial/cover.svg)

## What you need<a class="h-anchor" href="#what-you-need" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-you-need}

- An Apple Developer Program account and an app record in App Store Connect with a bundle ID.
- Xcode and a SwiftUI app for iOS 13 or later. That is the oldest iOS version the FullRevenue SDK supports, as its [Package.swift](https://github.com/RevenueCat/purchases-ios/blob/5.91.0/Package.swift) shows.
- A FullRevenue Cloud project. [Sign up free](https://up.vocostar.com/signup).
- An iPhone or simulator, and a sandbox tester account for real store purchases.

The flow has seven steps: create the product, connect the App Store, create the catalog, install the SDK, configure it, build the paywall, then test.

## Step 1: Create the subscription in App Store Connect<a class="h-anchor" href="#step-1-create-the-subscription-in-app-store-connect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-create-the-subscription-in-app-store-connect}

Apple's [App Store Connect help](https://developer.apple.com/help/app-store-connect/manage-subscriptions/offer-auto-renewable-subscriptions) lists the steps. In short:

1. In your app, open **Monetization, Subscriptions** and click **+** to create a **subscription group**. Give it a reference name such as `Pro`.
2. In the group, click **Create** and enter a reference name and a **Product ID**, for example `pro_monthly`. The product ID is permanent, so choose it with care.
3. Set the **Subscription Duration**, the **price**, and the countries where it is available.
4. Add a localized display name and description.
5. Fill in the review information.

Apple says your first auto-renewable subscription must be submitted together with a new app version. Until then, the subscription page offers **Add for Review** next to the app version.

**Common error:** the SDK returns an empty offering and logs that products could not be found. The usual causes are a mistyped product ID, a product whose details are incomplete, or a product that is not available in your tester's country. Check each in App Store Connect.

## Step 2: Connect the App Store to FullRevenue<a class="h-anchor" href="#step-2-connect-the-app-store-to-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-connect-the-app-store-to-fullrevenue}

In the FullRevenue dashboard, add an **App Store** app with your bundle ID. The [App Store guide](https://up.vocostar.com/docs/guides/app-store) walks through the two things FullRevenue needs.

**An In-App Purchase key.** FullRevenue uses it to call Apple's App Store Server API and confirm each purchase.

1. Open [App Store Connect, Users and Access, Integrations, In-App Purchase](https://appstoreconnect.apple.com/access/integrations/api/subs).
2. Click **+**, name the key `FullRevenue` and click **Generate**.
3. Download the `.p8` file. Apple lets you download it once.
4. Copy the **Key ID** and the **Issuer ID**.
5. In FullRevenue, open the app, drop in the `.p8` file, fill in both IDs and click **Check credentials**.

Without the key, FullRevenue still verifies StoreKit 2 signed transactions against Apple's root certificate, but it knows only what the device sent: no renewal state and no history.

**The notification URL.** Apple's [App Store Server Notifications](https://developer.apple.com/documentation/appstoreservernotifications) tell FullRevenue about renewals, cancellations and refunds when they happen. Copy the app's URL from the dashboard. On FullRevenue Cloud it looks like `https://up.vocostar.com/v1/notifications/apple/{app_id}`. In App Store Connect, open your app, then **App Information, App Store Server Notifications**. Per Apple's [setup page](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/enter-server-urls-for-app-store-server-notifications), set a **Production Server URL** and a **Sandbox Server URL**, and choose **Version 2** for each. If you give only a production URL, Apple sends both environments there.

The full list of notification types is in [App Store Server Notifications V2](https://up.vocostar.com/blog/app-store-server-notifications-v2).

## Step 3: Create the product, entitlement and offering<a class="h-anchor" href="#step-3-create-the-product-entitlement-and-offering" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-create-the-product-entitlement-and-offering}

Your app should never check a product ID. It checks an **entitlement**, which is the access a customer has. In FullRevenue's dashboard:

1. **Products:** add `pro_monthly` for the App Store app, type subscription, one month.
2. **Entitlements:** add `pro` and attach the product.
3. **Offerings:** create `default` with a `$rc_monthly` package that holds the product, and make it current.

The [products and entitlements](https://up.vocostar.com/docs/concepts/products-and-entitlements) and [offerings and packages](https://up.vocostar.com/docs/concepts/offerings-and-packages) pages explain each field. Later you can add a yearly plan to the same entitlement without shipping an app update.

![FullRevenue dashboard page listing an offering with its packages and attached products](/blog/assets/swiftui-subscriptions-tutorial/offerings.png)

## Step 4: Install the FullRevenue SDK with Swift Package Manager<a class="h-anchor" href="#step-4-install-the-fullrevenue-sdk-with-swift-package-manager" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-4-install-the-fullrevenue-sdk-with-swift-package-manager}

In Xcode, choose **File, Add Package Dependencies** and enter `https://github.com/RevenueCat/purchases-ios`. Set the dependency rule to **Exact Version** `5.91.0`, then add the `RevenueCat` product to your app target. In a `Package.swift` file, the same dependency reads:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">package</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">url</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://github.com/RevenueCat/purchases-ios</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">exact</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">5.91.0</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Product: "RevenueCat". Add "RevenueCatUI" only if you use FullRevenue's paywall templates.</span></span></code></pre></div>

If your app uses CocoaPods, add `pod 'RevenueCat', '5.91.0'` to the Podfile instead.

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `RevenueCat` and calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account. The [iOS SDK guide](https://up.vocostar.com/docs/sdks/ios) lists every install option.

## Step 5: Configure the SDK with your app's key<a class="h-anchor" href="#step-5-configure-the-sdk-with-your-apps-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-5-configure-the-sdk-with-your-apps-key}

Call `configure` once, when the app starts. On FullRevenue Cloud there is nothing else to set, because the SDK already sends its requests to `https://up.vocostar.com`.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> RevenueCat</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> SwiftUI</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-punct)">@</span><span style="color:var(--code-keyword)">main</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">struct</span><span style="color:var(--code-type)"> FocusApp</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-type)"> App </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    init</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        Purchases.logLevel </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> .debug</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_YourPublicKey</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    var</span><span style="color:var(--code-fg)"> body: </span><span style="color:var(--code-keyword)">some</span><span style="color:var(--code-fg)"> Scene </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        WindowGroup</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-function)"> ContentView</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Use the app's public key from FullRevenue (`appl_...`). For development without any Apple account, create a **Test Store** app and use its `test_...` key. Test Store keys work only in Debug builds: in a Release build the SDK shows a "Wrong API Key" alert and stops the app on purpose. Ship with the `appl_` key.

**Expected output:** in Xcode's console, a debug log shows the SDK's requests going to `up.vocostar.com`, and `Purchases is configured`.

**Self-hosting?** Set `Purchases.proxyURL` to your own server before `configure`, and set entitlement verification to `.disabled`, because your server signs its responses with its own key. The [iOS SDK guide](https://up.vocostar.com/docs/sdks/ios) shows the code.

**Already ship the RevenueCat SDK?** You can keep it. Set `Purchases.proxyURL` to `https://up.vocostar.com` before `configure`, set entitlement verification to `.disabled`, and call `syncPurchases()` once after the update. If you ran the importer, your existing RevenueCat key keeps working. [Connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app) shows the code, and [Migrate from RevenueCat](https://up.vocostar.com/migrate-from-revenuecat) gives the order of steps.

## Step 6: Load offerings, buy, restore and check access<a class="h-anchor" href="#step-6-load-offerings-buy-restore-and-check-access" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-6-load-offerings-buy-restore-and-check-access}

Keep the purchase logic in one observable model. These calls are the SDK's public API.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> RevenueCat</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> SwiftUI</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-punct)">@</span><span style="color:var(--code-keyword)">MainActor</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">final</span><span style="color:var(--code-keyword)"> class</span><span style="color:var(--code-type)"> PaywallModel</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-type)"> ObservableObject </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    @</span><span style="color:var(--code-keyword)">Published</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> packages: </span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-fg)">Package</span><span style="color:var(--code-punct)">]</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> []</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    @</span><span style="color:var(--code-keyword)">Published</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> customerInfo: CustomerInfo</span><span style="color:var(--code-punct)">?</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    @</span><span style="color:var(--code-keyword)">Published</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> message: </span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">?</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    var</span><span style="color:var(--code-fg)"> isPro: </span><span style="color:var(--code-type)">Bool</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> customerInfo</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.entitlements</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]?</span><span style="color:var(--code-fg)">.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    func</span><span style="color:var(--code-function)"> load</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        do</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            let</span><span style="color:var(--code-fg)"> offerings </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">offerings</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            packages </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings.current</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.availablePackages </span><span style="color:var(--code-punct)">??</span><span style="color:var(--code-fg)"> []</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">customerInfo</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            message </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> error.localizedDescription</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // Keeps the screen in sync after renewals, restores and purchases on other devices.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    func</span><span style="color:var(--code-function)"> watch</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> info </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Purchases.shared.customerInfoStream </span><span style="color:var(--code-punct)">{</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> info </span><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    func</span><span style="color:var(--code-function)"> buy</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">_</span><span style="color:var(--code-fg)"> package: Package</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        do</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            let</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">package</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-keyword)"> package</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            if</span><span style="color:var(--code-punct)"> !</span><span style="color:var(--code-fg)">result.userCancelled </span><span style="color:var(--code-punct)">{</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> result.customerInfo </span><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-fg)"> ErrorCode.</span><span style="color:var(--code-function)">purchaseCancelledError</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">            // The customer closed the sheet. Show nothing.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            message </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> error.localizedDescription</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    func</span><span style="color:var(--code-function)"> restore</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        do</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">restorePurchases</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        catch</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> message </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> error.localizedDescription </span><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Then the SwiftUI view:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">struct</span><span style="color:var(--code-type)"> PaywallView</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-type)"> View </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    @</span><span style="color:var(--code-keyword)">StateObject</span><span style="color:var(--code-keyword)"> private</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> model </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> PaywallModel</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    var</span><span style="color:var(--code-fg)"> body: </span><span style="color:var(--code-keyword)">some</span><span style="color:var(--code-fg)"> View </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        VStack</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">spacing</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 16</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            if</span><span style="color:var(--code-fg)"> model.isPro </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-function)">                Text</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">You have Pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">font</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">.title2</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            }</span><span style="color:var(--code-keyword)"> else</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-function)">                ForEach</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">model.packages, </span><span style="color:var(--code-function)">id</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> \.identifier</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> package</span><span style="color:var(--code-keyword)"> in</span></span>&#10;<span class="line"><span style="color:var(--code-function)">                    Button</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-function)">                        Task</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> model.</span><span style="color:var(--code-function)">buy</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">package</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">                    }</span><span style="color:var(--code-function)"> label</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-function)">                        Text</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">\(</span><span style="color:var(--code-keyword)">package</span><span style="color:var(--code-string)">.storeProduct.localizedTitle</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-string)">, </span><span style="color:var(--code-punct)">\(</span><span style="color:var(--code-keyword)">package</span><span style="color:var(--code-string)">.localizedPriceString</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">                            .</span><span style="color:var(--code-function)">frame</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">maxWidth</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .infinity</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">                    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">                    .</span><span style="color:var(--code-function)">buttonStyle</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">.borderedProminent</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">                }</span></span>&#10;<span class="line"><span style="color:var(--code-function)">                Button</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Restore purchases</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-function)"> Task</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> model.</span><span style="color:var(--code-function)">restore</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            if</span><span style="color:var(--code-keyword)"> let</span><span style="color:var(--code-fg)"> message </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> model.message </span><span style="color:var(--code-punct)">{</span><span style="color:var(--code-function)"> Text</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">message</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">foregroundStyle</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">.red</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">padding</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">task</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> model.</span><span style="color:var(--code-function)">load</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">task</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> model.</span><span style="color:var(--code-function)">watch</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Put a visible **Restore purchases** button, terms and a privacy link on your paywall, as FullRevenue's example app does. [RevenueCat advises](https://www.revenuecat.com/docs/getting-started/restoring-purchases) calling restore only from a button. The [restore guide](https://up.vocostar.com/docs/help/restore-purchases) explains who owns a restored purchase when two accounts share an Apple ID.

### What happens when the customer taps buy<a class="h-anchor" href="#what-happens-when-the-customer-taps-buy" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-when-the-customer-taps-buy}

![Sequence diagram: the app asks FullRevenue for offerings, StoreKit shows the sheet, the SDK posts the signed transaction to FullRevenue, FullRevenue verifies it with Apple and returns customer info](/blog/assets/swiftui-subscriptions-tutorial/purchase-sequence.svg)

1. `offerings()` calls `GET /v1/subscribers/{id}/offerings` on FullRevenue and loads the matching products from StoreKit.
2. `purchase(package:)` shows Apple's payment sheet.
3. The SDK posts the signed transaction to `POST /v1/receipts`.
4. FullRevenue verifies the signature and, with the In-App Purchase key, reads the customer's history from Apple.
5. FullRevenue answers with customer info. The `pro` entitlement is now active, and your webhook receives an `INITIAL_PURCHASE` event.

## Step 7: Test in the sandbox<a class="h-anchor" href="#step-7-test-in-the-sandbox" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-7-test-in-the-sandbox}

1. In App Store Connect, open **Users and Access, Sandbox** and create a sandbox tester.
2. On the device, sign in with it under **Settings, App Store, Sandbox Account**. TestFlight builds also use sandbox purchases.
3. Run the app with the `appl_` key. Buy the plan. Sandbox subscriptions renew in minutes, so you can watch renewals and expirations arrive.
4. Check the customer in the FullRevenue dashboard. The purchase is marked **sandbox**.
5. For StoreKit testing inside Xcode, save the StoreKit test certificate on the app. See [sandbox testing](https://up.vocostar.com/docs/guides/sandbox-testing).

Run a sandbox purchase before you ship, and tell us what you find in a [GitHub issue](https://github.com/fullappio/fullrevenue/issues).

## Common errors and fixes<a class="h-anchor" href="#common-errors-and-fixes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#common-errors-and-fixes}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Symptom</th>
<th>Cause</th>
<th>Fix</th>
</tr>
</thead>
<tbody>
<tr>
<td>Empty offering</td>
<td>Product ID mismatch or product not ready</td>
<td>Match the ID exactly in FullRevenue's product and App Store Connect</td>
</tr>
<tr>
<td>"Wrong API Key" alert</td>
<td>A <code>test_</code> key in a Release build</td>
<td>Use the <code>appl_</code> key for Release</td>
</tr>
<tr>
<td>Purchase succeeds, entitlement not active</td>
<td>Product not attached to the <code>pro</code> entitlement</td>
<td>Attach it in the dashboard. See <a href="https://up.vocostar.com/docs/help/entitlement-not-active">entitlement not active</a></td>
</tr>
<tr>
<td>Purchase retries forever</td>
<td>FullRevenue answered 5xx, for example a missing In-App Purchase key (code 7234)</td>
<td>Add the key. A 5xx tells the SDK to keep the transaction and retry. See <a href="https://up.vocostar.com/docs/help/receipt-errors-4xx-vs-5xx">4xx vs 5xx</a></td>
</tr>
<tr>
<td>Logs say signature verification failed</td>
<td>The RevenueCat SDK, or a self-hosted server, with verification left on</td>
<td>Set <code>.disabled</code>, as the notes under Step 5 say</td>
</tr>
<tr>
<td>No notifications arrive</td>
<td>Wrong URL, or the Sandbox URL is empty</td>
<td>See <a href="https://up.vocostar.com/docs/help/store-notifications-not-arriving">notifications not arriving</a></td>
</tr>
</tbody>
</table></div>

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. [Create an account](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.
2. Add your App Store app, the In-App Purchase key and the notification URL (Step 2).
3. Create the product, the `pro` entitlement and the `default` offering (Step 3).
4. Add the FullRevenue SDK and configure it with your `appl_` key (Steps 4 and 5).
5. Add a webhook under **Integrations, Webhooks** to tell your own backend about purchases.

If you already use RevenueCat, the [migration guide](https://up.vocostar.com/blog/migrating-from-revenuecat-without-data-loss) shows how to move without losing a subscriber.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup)

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Do I need a server to add subscriptions to a SwiftUI app?<a class="h-anchor" href="#do-i-need-a-server-to-add-subscriptions-to-a-swiftui-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-server-to-add-subscriptions-to-a-swiftui-app}

You need something that verifies purchases and keeps entitlement state, and you can use a hosted or self-hosted backend for that. FullRevenue does it for you: the SDK posts each purchase, and FullRevenue checks it with Apple and returns the customer's entitlements.

### Is StoreKit 2 required?<a class="h-anchor" href="#is-storekit-2-required" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-storekit-2-required}

You do not call StoreKit 2 yourself when you use the SDK. FullRevenue verifies StoreKit 2 signed transactions against Apple's certificate chain, and it needs the In-App Purchase key to read history and renewal state. StoreKit 1 receipts also need that key.

### How do I check whether a user is subscribed in SwiftUI?<a class="h-anchor" href="#how-do-i-check-whether-a-user-is-subscribed-in-swiftui" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-check-whether-a-user-is-subscribed-in-swiftui}

Read `customerInfo.entitlements["pro"]?.isActive`. Call `Purchases.shared.customerInfo()` for a one-time read, or loop over `Purchases.shared.customerInfoStream` to update the screen when the state changes.

### What URL do I give App Store Connect for server notifications?<a class="h-anchor" href="#what-url-do-i-give-app-store-connect-for-server-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-url-do-i-give-app-store-connect-for-server-notifications}

Use the app's notification URL from FullRevenue, in the form `https://up.vocostar.com/v1/notifications/apple/{app_id}`. Set it for production and sandbox, and choose Version 2.

### Can I test without an Apple account?<a class="h-anchor" href="#can-i-test-without-an-apple-account" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-test-without-an-apple-account}

Yes. Create a Test Store app in FullRevenue and use its `test_` key in a Debug build. The SDK shows a Test Store dialog instead of Apple's sheet. It proves your code path, not Apple's.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
