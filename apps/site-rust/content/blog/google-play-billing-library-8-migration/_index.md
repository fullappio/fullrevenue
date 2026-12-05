+++
title = "Google Play Billing Library 8: deadline and migration | FullRevenue"
description = "Play rejects app updates on Billing Library 7 since August 31, 2026, with extensions to November 1. What changed in version 8 and the SDK versions to pick."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "google-play-billing-library-8-migration"
path = "/blog/google-play-billing-library-8-migration"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Google Play Billing Library 8: deadline and migration {#google-play-billing-library-8-deadline-and-migration}

Since August 31, 2026, Google Play only accepts new apps and app updates that use Play Billing Library 8 or later. Teams that asked Google for an extension can keep shipping on version 7 until November 1, 2026. The apps already on people's phones keep working, so the deadline blocks your next release, not your current purchases. If your app uses the RevenueCat SDK, version 9.0.0 of the Android, React Native and Flutter SDKs moved to Billing Library 8. If you use Flutter's `in_app_purchase`, version 0.5.0 of its Android package made the same move.

This post covers the dates, the APIs that version 8 removed, the code to change, the version to pick for Flutter, React Native and Expo apps, and the one change that can quietly break restores. Every fact about Google and RevenueCat links its source and was checked on October 26, 2026.

![Google Play Billing Library deadlines from version 5 to 9, with the August 31, 2026 deadline for version 7 marked](/blog/assets/google-play-billing-library-8-migration/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **The deadline:** new apps and updates must use Billing Library 8 or later since August 31, 2026. An extension, which you request in Play Console, runs to November 1, 2026 ([Google](https://developer.android.com/google/play/billing/deprecation-faq)).
- **Existing installs keep working.** Google says unmaintained APKs do not need updates; only new apps and updates must use a supported version ([Google](https://developer.android.com/google/play/billing/deprecation-faq)).
- **Removed in 8.0.0:** `queryPurchaseHistory()`, `querySkuDetailsAsync()`, the no-argument `enablePendingPurchases()` and the string version of `queryPurchasesAsync()`. The product details callback also has a new signature ([Google](https://developer.android.com/google/play/billing/release-notes)).
- **Package versions:** RevenueCat's purchases-android, react-native-purchases and purchases-flutter use Billing Library 8 from 9.0.0 ([RevenueCat](https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8)). Flutter's `in_app_purchase_android` uses it from 0.5.0 ([pub.dev](https://pub.dev/packages/in_app_purchase_android/changelog)).
- **The trap:** version 8 can no longer read consumed one-time purchases, so an app without logins cannot restore them from the device. Plan an order ID restore for support cases.

## The dates Google set<a class="h-anchor" href="#the-dates-google-set" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-dates-google-set}

Google publishes one deadline per library version on its [deprecation FAQ](https://developer.android.com/google/play/billing/deprecation-faq), updated on October 23, 2026. Each version stops being accepted on August 31, one year after the version before it, with an extension to November 1 of the same year.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Billing Library version</th>
<th>New apps and updates must move off it by</th>
<th>Extension until</th>
</tr>
</thead>
<tbody>
<tr>
<td>5</td>
<td>August 31, 2024</td>
<td>November 1, 2024</td>
</tr>
<tr>
<td>6</td>
<td>August 31, 2025</td>
<td>November 1, 2025</td>
</tr>
<tr>
<td>7</td>
<td>August 31, 2026</td>
<td>November 1, 2026</td>
</tr>
<tr>
<td>8</td>
<td>August 31, 2027</td>
<td>November 1, 2027</td>
</tr>
<tr>
<td>9</td>
<td>August 31, 2028</td>
<td>November 1, 2028</td>
</tr>
</tbody>
</table></div>

The table also tells you which version to pick. Any 8.x release satisfies today's rule, but version 8 reaches its own deadline in August 2027. Moving straight to version 9 gives your Android code a year longer before the next forced upgrade.

## What happens if you miss it<a class="h-anchor" href="#what-happens-if-you-miss-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-if-you-miss-it}

The deadline is a publishing gate. When your app uses an unsupported version, Play Console shows a warning, and Google says you open the extension form from that warning's details page under **Policy status** ([Google](https://developer.android.com/google/play/billing/deprecation-faq)). Without an extension, Play Console will not accept the update.

Nothing changes for customers who already installed your app. Their purchases and renewals keep working, because Google bills subscriptions on its own schedule whatever library version the app was built with. The risk is a different one: a crash fix or an urgent release that Play Console refuses because the billing code is out of date. Upgrade before you need a hotfix.

## What changed in Billing Library 8<a class="h-anchor" href="#what-changed-in-billing-library-8" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-changed-in-billing-library-8}

Version 8.0.0 shipped on June 30, 2025. Google's [release notes](https://developer.android.com/google/play/billing/release-notes) and [migration guide](https://developer.android.com/google/play/billing/migrate-gpblv8) list four removed APIs and one changed callback.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Removed or changed</th>
<th>Replacement</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>queryPurchaseHistory()</code></td>
<td>No device replacement for consumed purchases; see <a href="https://developer.android.com/google/play/billing/query-purchase-history">query purchase history</a></td>
</tr>
<tr>
<td><code>querySkuDetailsAsync()</code></td>
<td><code>queryProductDetailsAsync()</code></td>
</tr>
<tr>
<td><code>enablePendingPurchases()</code> with no arguments</td>
<td><code>enablePendingPurchases(PendingPurchasesParams.newBuilder().enableOneTimeProducts().build())</code></td>
</tr>
<tr>
<td><code>queryPurchasesAsync(String skuType, listener)</code></td>
<td><code>queryPurchasesAsync(QueryPurchasesParams, listener)</code></td>
</tr>
<tr>
<td><code>onProductDetailsResponse(BillingResult, List&lt;ProductDetails&gt;)</code></td>
<td><code>onProductDetailsResponse(BillingResult, QueryProductDetailsResult)</code></td>
</tr>
</tbody>
</table></div>

Version 8 also added three useful things. `enableAutoServiceReconnection()` reconnects to Google Play by itself when you call an API while the service is disconnected. `queryProductDetailsAsync()` now reports products it could not fetch instead of dropping them silently. And `launchBillingFlow()` can return sub-response codes such as `PAYMENT_DECLINED_DUE_TO_INSUFFICIENT_FUNDS` and `USER_INELIGIBLE`, which help you show a better error message.

### The code to change<a class="h-anchor" href="#the-code-to-change" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-code-to-change}

If you call the library yourself in Kotlin, the client setup and the product query are the two places that usually break the build. Here is the setup Google shows in its [integration guide](https://developer.android.com/google/play/billing/integrate), with automatic reconnection turned on:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> billingClient </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> BillingClient.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">(context)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">setListener</span><span style="color:var(--code-fg)">(purchasesUpdatedListener)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">enablePendingPurchases</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        PendingPurchasesParams.</span><span style="color:var(--code-function)">newBuilder</span><span style="color:var(--code-fg)">().</span><span style="color:var(--code-function)">enableOneTimeProducts</span><span style="color:var(--code-fg)">().</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">enableAutoServiceReconnection</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span></code></pre></div>

Google asks you not to call `startConnection()` again from `onBillingServiceDisconnected()` once automatic reconnection is on. Leave that method empty, or use it only to log the disconnection.

The product query now hands you a result object with two lists:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-fg)">billingClient.</span><span style="color:var(--code-function)">queryProductDetailsAsync</span><span style="color:var(--code-fg)">(params) { billingResult, result </span><span style="color:var(--code-keyword)">-></span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-fg)"> (billingResult.responseCode </span><span style="color:var(--code-punct)">!=</span><span style="color:var(--code-fg)"> BillingClient.BillingResponseCode.OK) </span><span style="color:var(--code-keyword)">return</span><span style="color:var(--code-fg)">@queryProductDetailsAsync</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-fg)"> (details </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> result.productDetailsList) {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Show this product on the paywall.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-fg)"> (missing </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> result.unfetchedProductList) {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Log it: the product id is wrong, inactive, or has no offer for this user.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

Log the unfetched products. A paywall that shows two plans instead of three is a common bug after a Play Console change, and this list now tells you which product went missing.

### Later releases you should know about<a class="h-anchor" href="#later-releases-you-should-know-about" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#later-releases-you-should-know-about}

Three later releases change what you can support. Version 8.1.0 raised `minSdkVersion` to 23 and added `Purchase.isSuspended()` for subscriptions that are suspended, which Google says should not get access. Version 9.0.0 raised `targetSdkVersion` to 35 and now returns `BILLING_UNAVAILABLE` instead of `ERROR` when the system blocks the Play Store, for example in a kids mode. Version 9.1.0 added APIs for Google's billing choice programs ([Google](https://developer.android.com/google/play/billing/release-notes)).

## Which package version to use<a class="h-anchor" href="#which-package-version-to-use" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-package-version-to-use}

Most cross-platform apps never call the Billing Library directly. The library comes inside a package, so the upgrade is a package upgrade.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What your app uses</th>
<th>First version on Billing Library 8</th>
<th>Source</th>
</tr>
</thead>
<tbody>
<tr>
<td>RevenueCat purchases-android</td>
<td>9.0.0</td>
<td><a href="https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8">RevenueCat</a></td>
</tr>
<tr>
<td>react-native-purchases (React Native and Expo)</td>
<td>9.0.0</td>
<td><a href="https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8">RevenueCat</a></td>
</tr>
<tr>
<td>purchases_flutter</td>
<td>9.0.0</td>
<td><a href="https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8">RevenueCat</a></td>
</tr>
<tr>
<td>purchases-capacitor, purchases-unity, purchases-kmp</td>
<td>11.0.0, 8.0.0, 2.0.0</td>
<td><a href="https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8">RevenueCat</a></td>
</tr>
<tr>
<td>Flutter <code>in_app_purchase_android</code></td>
<td>0.5.0 (0.5.5 moved to 9.1.0)</td>
<td><a href="https://pub.dev/packages/in_app_purchase_android/changelog">pub.dev</a></td>
</tr>
</tbody>
</table></div>

A major version of the RevenueCat SDK can include other breaking changes, so read the release notes for your platform before you bump it. The Android 9.0.0 release, for example, also removed `copy` functions from public data classes ([GitHub](https://github.com/RevenueCat/purchases-android/releases/tag/9.0.0)). Today RevenueCat's purchases-android builds against Billing Library 8.3.0 and needs Android 6.0 (API 23) or later ([GitHub](https://github.com/RevenueCat/purchases-android/blob/main/gradle/libs.versions.toml)).

For Expo apps the upgrade happens in a development build, not in Expo Go. Bump the package, run a new native build, and upload it to an internal testing track to check the Play Console warning has cleared.

## The restore problem with consumables<a class="h-anchor" href="#the-restore-problem-with-consumables" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-restore-problem-with-consumables}

This is the change that can hurt customers. Starting with Billing Library 8, Google removed the ability to read consumed one-time purchases from the device. RevenueCat's documentation says its SDKs on this version therefore cannot restore those purchases ([RevenueCat](https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8)). Subscriptions and non-consumables still restore normally, because `queryPurchasesAsync()` returns everything the customer still owns.

The problem only matters if two things are true. Your app sells or once sold consumables, such as credits or coins, and it has no login, so a customer who reinstalls or changes phones gets a new anonymous ID. That customer's past credit purchases no longer come back with a tap on **Restore**.

You have three ways to handle it:

1. **Add accounts.** A customer who logs in keeps the same app user ID on every device, so the backend already knows their purchases.
2. **Back up the anonymous ID.** Android Auto Backup can restore the SDK's stored app user ID on a new phone. RevenueCat notes this does not cover every device.
3. **Restore by order ID.** Every Google Play receipt email has an order ID that starts with `GPA.`. Support can use it to find the purchase on the server and move it to the customer's new ID.

FullRevenue supports the third path for Google Play and the App Store. One call to the REST API finds the purchase with Google's Orders API and gives it to the customer under your project's transfer behavior ([API reference](/docs/api/rest-v2#restore-a-purchase-by-its-store-order-id)):

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/customers/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_USER_ID/actions/restore_purchase_by_order_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"order_id":"GPA.3372-4157-7914-56870"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

The Play service account needs the "View financial data" permission for this lookup. Our post on [looking up a purchase by order ID](/blog/look-up-purchase-by-order-id) explains the support flow for both stores.

## A checklist for the upgrade<a class="h-anchor" href="#a-checklist-for-the-upgrade" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#a-checklist-for-the-upgrade}

1. **Find your version.** Open Play Console, **Policy status**, and read the warning, or check the package version in your `build.gradle`, `pubspec.lock` or `package-lock.json`.
2. **Request the extension now** if you cannot ship a new build before November 1, 2026.
3. **Upgrade the package** to a release on Billing Library 8 or, better, 9. Read its release notes for other breaking changes.
4. **Check `minSdkVersion`.** Billing Library 8.1.0 and later need Android 6.0 (API 23).
5. **Test a purchase, a renewal and a restore** with a license tester on an internal testing track. Our [testing guide](/blog/sandbox-testing-in-app-purchases) shows the setup.
6. **Test consumables on a fresh install.** If restore no longer brings them back, decide between accounts, backup and order ID restores before you release.
7. **Upload to Play Console** and confirm the warning disappears from **Policy status**.

## How FullRevenue fits in<a class="h-anchor" href="#how-fullrevenue-fits-in" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-fullrevenue-fits-in}

FullRevenue is an open-source backend for in-app purchases that works with the RevenueCat SDK. New apps install the [FullRevenue SDK](/docs/sdks), which is built from RevenueCat's MIT-licensed SDKs, so its code says `import RevenueCat` even though it needs no RevenueCat account. Its current releases are past 9.0.0 on every platform: 10.23.3 for [Android](/docs/sdks/android), 10.13.2 for [Flutter](/docs/sdks/flutter) and 10.10.2 for [React Native and Expo](/docs/sdks/react-native). They use Billing Library 8 or later, so they meet the deadline.

The server checks Google Play purchases with the Play Developer API, receives real-time developer notifications, and scans for voided purchases every day ([Google Play setup](/docs/guides/google-play)). FullRevenue has run next to RevenueCat in a production app since October 2, 2026, and a real App Store sandbox purchase has run end to end on a physical iPhone. A real Google Play purchase has not yet run end to end, so test a Play purchase with your own license tester before you rely on it.

**Switching from RevenueCat? Keep your SDK and change one line.** The RevenueCat SDK accepts a proxy URL, so an app on RevenueCat can point it at FullRevenue and keep its code, offerings and customers. RevenueCat charges 1% of all tracked revenue once you pass $2,500 a month ([RevenueCat](https://www.revenuecat.com/pricing)). Compare your own numbers with the [RevenueCat fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator), read the [FullRevenue vs RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat), or see [pricing](https://up.vocostar.com/pricing).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is the Google Play Billing Library deadline in 2026?<a class="h-anchor" href="#what-is-the-google-play-billing-library-deadline-in-2026" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-google-play-billing-library-deadline-in-2026}

Since August 31, 2026, new apps and updates must use Billing Library 8 or later. Apps that requested an extension in Play Console can ship on version 7 until November 1, 2026 ([Google](https://developer.android.com/google/play/billing/deprecation-faq)).

### Will my app stop selling if I do not update the Billing Library?<a class="h-anchor" href="#will-my-app-stop-selling-if-i-do-not-update-the-billing-library" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#will-my-app-stop-selling-if-i-do-not-update-the-billing-library}

No. Google says existing apps keep working and only new apps and updates must use a supported version ([Google](https://developer.android.com/google/play/billing/deprecation-faq)). You will not be able to publish an update until you upgrade, which is a problem the day you need a fix.

### Should I upgrade to Billing Library 8 or 9?<a class="h-anchor" href="#should-i-upgrade-to-billing-library-8-or-9" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-upgrade-to-billing-library-8-or-9}

Either meets the current rule. Version 8 must itself be replaced by August 31, 2027, while version 9 is accepted until August 31, 2028, so version 9 gives you a year more. Check that your package supports it first.

### Which RevenueCat SDK version uses Billing Library 8?<a class="h-anchor" href="#which-revenuecat-sdk-version-uses-billing-library-8" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-revenuecat-sdk-version-uses-billing-library-8}

Version 9.0.0 and later of purchases-android, react-native-purchases and purchases-flutter. Capacitor uses it from 11.0.0, Unity from 8.0.0 and Kotlin Multiplatform from 2.0.0 ([RevenueCat](https://www.revenuecat.com/docs/known-store-issues/play-billing-library/restore-consumable-purchases-bc8)).

### Why can't my app restore consumable purchases after the upgrade?<a class="h-anchor" href="#why-cant-my-app-restore-consumable-purchases-after-the-upgrade" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-cant-my-app-restore-consumable-purchases-after-the-upgrade}

Billing Library 8 removed the way to read consumed one-time purchases from the device. Apps with logins keep them on the server. Apps without logins need app backups or a support flow that restores a purchase from the order ID on the receipt email.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
