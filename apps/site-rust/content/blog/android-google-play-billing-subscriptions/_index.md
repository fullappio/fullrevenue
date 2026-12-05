+++
title = "Android subscriptions with Google Play Billing, Kotlin and RTDN"
description = "Add Google Play subscriptions to an Android app in Kotlin: Play Console setup, a service account, real-time notifications on Pub/Sub and the FullRevenue SDK."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "android-google-play-billing-subscriptions"
path = "/blog/android-google-play-billing-subscriptions"
active_nav = "/blog"
og_type = "article"
image = "og/blog/android-google-play-billing-subscriptions.png"
image_width = 1200
image_height = 630
image_alt = "Android subscriptions with Google Play Billing, Kotlin and RTDN"
modified = "2026-11-23"
+++


# Android subscriptions with Google Play Billing, Kotlin and RTDN {#android-subscriptions-with-google-play-billing-kotlin-and-rtdn}

To add Google Play subscriptions to an Android app, create a subscription and base plan in Play Console, add the FullRevenue SDK (`com.revenuecat.purchases:purchases`, which wraps Google Play Billing), call `Purchases.configure` with your app's key, and call `awaitOfferings` and `awaitPurchase`. On the server side you need two things: a service account so the backend can read each purchase from the Google Play Developer API, and real-time developer notifications (RTDN) on Pub/Sub so it hears about renewals and refunds. FullRevenue is that backend.

![Architecture: an Android app using Google Play Billing through the SDK talks to FullRevenue, which talks to Google Play](/blog/assets/android-google-play-billing-subscriptions/cover.svg)

## What you need<a class="h-anchor" href="#what-you-need" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-you-need}

- A Google Play Console developer account and an app with a package name.
- A Google Cloud project (any project works for the service account and Pub/Sub topic).
- Android Studio and a Kotlin app.
- A FullRevenue Cloud project. [Sign up free](https://up.vocostar.com/signup).

Google's [Play Billing documentation](https://developer.android.com/google/play/billing/getting-ready) notes that by August 31, 2026, all new apps and updates to existing apps must use Billing Library version 8 or later. The FullRevenue SDK bundles the Billing Library: version 10.23.3 uses Billing Library 8.3.0 ([source](https://github.com/RevenueCat/purchases-android/blob/10.23.3/gradle/libs.versions.toml)). Keep the SDK current.

## Step 1: Create the subscription in Play Console<a class="h-anchor" href="#step-1-create-the-subscription-in-play-console" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-create-the-subscription-in-play-console}

Google's [help page](https://support.google.com/googleplay/android-developer/answer/140504) describes a three-level setup.

1. **Create the subscription.** On the Subscriptions page, click **Create subscription**. The Product ID must start with a number or a lowercase letter and be at most 40 characters. Add a name.
2. **Add a base plan.** Choose auto-renewing, prepaid or installments, then set the billing period, grace period and account hold.
3. **Set prices.** Use **Update prices** for bulk pricing by region.
4. **Activate.** Click **Save**, then **Activate**, so the base plan can be bought.

Write down the Product ID and the Base plan ID. FullRevenue's product ID for a Google Play subscription is `subscriptionId:basePlanId`, for example `pro:monthly`. A plain `pro` matches every base plan of that subscription.

## Step 2: Create a service account<a class="h-anchor" href="#step-2-create-a-service-account" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-create-a-service-account}

The service account is how FullRevenue reads each purchase from Google. It uses it to verify the purchase, acknowledge it (Google refunds purchases that nobody acknowledges within three days), look up refunds and run store actions such as refund and defer. Google's [security guidance](https://developer.android.com/google/play/billing/security) says to verify on a secure backend with `purchases.subscriptionsv2.get` and to acknowledge from the server so a purchase is not refunded when the customer does not reopen the app.

1. In [Google Cloud](https://console.cloud.google.com/apis/library/androidpublisher.googleapis.com), enable the **Google Play Android Developer API** for your project.
2. Under **IAM, Service accounts**, create a service account. Open it, choose **Keys, Add key, JSON**, and download the file.
3. In Play Console, open **Users and permissions** and invite the service account's email. Google's [API access guide](https://developers.google.com/android-publisher/getting_started) says billing needs "View financial data, orders, and cancellation survey responses" and "Manage orders and subscriptions". FullRevenue's guide also lists **View app information**.
4. In FullRevenue, create a **Google Play** app with your package name. Open it, drop in the JSON file and click **Check credentials**.

New Play Console permissions can take up to 36 hours to apply. Until then the check says the account "works but cannot see this app yet". Keep the JSON file secret. Anyone who holds it can read your orders.

Without a service account, FullRevenue answers 503 (code 7101) to a Google receipt, and the SDK keeps the purchase and retries once you add it.

## Step 3: Set up real-time developer notifications<a class="h-anchor" href="#step-3-set-up-real-time-developer-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-set-up-real-time-developer-notifications}

The purchase flow tells your backend about the first purchase. RTDN tells it about everything after that: renewals, cancellations, grace periods, account holds, refunds. Google says RTDN runs on Cloud Pub/Sub, and that you must call the Developer API after each message to get the complete status. FullRevenue does that for you.

![Path of a notification: Google Play publishes to a Pub/Sub topic, a push subscription delivers it to FullRevenue, and FullRevenue reads the purchase from the Play Developer API](/blog/assets/android-google-play-billing-subscriptions/rtdn-path.svg)

1. Copy the app's notification URL from FullRevenue. It looks like `https://up.vocostar.com/v1/notifications/google/{app_id}`.
2. In [Google Cloud, Pub/Sub](https://console.cloud.google.com/cloudpubsub/topic/list), create a topic named `projects/{project_id}/topics/{topic_name}`.
3. Give `google-play-developer-notifications@system.gserviceaccount.com` the **Pub/Sub Publisher** role on the topic. Google's guide gives this exact account.
4. Add a subscription to the topic with delivery type **Push** and the FullRevenue URL as the endpoint. Google suggests push when you are unsure, because it is easier to implement.
5. In Play Console, open **Monetize, Monetization setup**, find **Real-time developer notifications**, enable it, paste the full topic name, and choose either **Subscriptions and voided purchases only** or all notifications for subscriptions and one-time products. Click **Send test message**, then **Save changes**.
6. In FullRevenue, the app's notification status turns **Ready** when the test message arrives.

**If publishing fails.** RevenueCat's [notification guide](https://www.revenuecat.com/docs/platform-resources/server-notifications/google-server-notifications) notes that organizations created after May 3, 2024 have "Domain Restricted Sharing" enabled by default, which can block the Google service account. Override that constraint at the project level.

**What FullRevenue answers.** It returns 200 when a message is handled, a duplicate, for another package or about an invalid token, so Pub/Sub stops retrying. It returns 500 or 503 for temporary failures, so Pub/Sub delivers again. FullRevenue also asks Google once a day for voided purchases of the last 30 days, as a backup for missed refund messages.

### The notification types<a class="h-anchor" href="#the-notification-types" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-notification-types}

Google's [RTDN reference](https://developer.android.com/google/play/billing/rtdn-reference) defines these subscription types. These are the ones that change access:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Type</th>
<th>Value</th>
<th>Meaning</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>SUBSCRIPTION_PURCHASED</code></td>
<td>4</td>
<td>A new subscription was purchased</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_RENEWED</code></td>
<td>2</td>
<td>An active subscription renewed</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_IN_GRACE_PERIOD</code></td>
<td>6</td>
<td>The subscription entered a grace period</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_ON_HOLD</code></td>
<td>5</td>
<td>The subscription entered account hold</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_RECOVERED</code></td>
<td>1</td>
<td>Recovered from hold or resumed from pause</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_CANCELED</code></td>
<td>3</td>
<td>Canceled voluntarily or involuntarily</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_EXPIRED</code></td>
<td>13</td>
<td>The subscription expired</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_REVOKED</code></td>
<td>12</td>
<td>Revoked before expiry</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_PAUSED</code></td>
<td>10</td>
<td>The subscription was paused</td>
</tr>
<tr>
<td><code>SUBSCRIPTION_DEFERRED</code></td>
<td>9</td>
<td>The renewal time was extended</td>
</tr>
</tbody>
</table></div>

Voided-purchase messages (product type 1 for subscriptions, 2 for one-time products) carry refunds and chargebacks.

## Step 4: Create the catalog in FullRevenue<a class="h-anchor" href="#step-4-create-the-catalog-in-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-4-create-the-catalog-in-fullrevenue}

1. **Products:** add `pro:monthly` to the Google Play app.
2. **Entitlements:** add `pro` and attach the product.
3. **Offerings:** create `default` with a `$rc_monthly` package holding the product, and make it current.

See [products and entitlements](https://up.vocostar.com/docs/concepts/products-and-entitlements). The same offering can hold an App Store product too, so one catalog serves both stores.

![FullRevenue dashboard page listing an offering with its packages and attached products](/blog/assets/android-google-play-billing-subscriptions/offerings.png)

## Step 5: Add the FullRevenue SDK and configure it with your key<a class="h-anchor" href="#step-5-add-the-fullrevenue-sdk-and-configure-it-with-your-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-5-add-the-fullrevenue-sdk-and-configure-it-with-your-key}

Add the dependency from Maven Central. The FullRevenue SDK is published there under the group `com.revenuecat.purchases`.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// build.gradle.kts (module)</span></span>&#10;<span class="line"><span style="color:var(--code-function)">dependencies</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    implementation</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"com.revenuecat.purchases:purchases:10.23.3"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

Call `configure` once, in your `Application` class. On FullRevenue Cloud there is nothing else to set, because the SDK already sends its requests to `https://up.vocostar.com`.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> android.app.Application</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.Purchases</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.PurchasesConfiguration</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">class</span><span style="color:var(--code-type)"> MainApplication</span><span style="color:var(--code-fg)"> : </span><span style="color:var(--code-type)">Application</span><span style="color:var(--code-fg)">() {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    override</span><span style="color:var(--code-keyword)"> fun</span><span style="color:var(--code-function)"> onCreate</span><span style="color:var(--code-fg)">() {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        super</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">onCreate</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-fg)">(PurchasesConfiguration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-keyword)">this</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-string)">"goog_YourPublicKey"</span><span style="color:var(--code-fg)">).</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">())</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so your code imports `com.revenuecat.purchases.*` and calls `Purchases`. It sends every request to FullRevenue, including diagnostics, paywall events and ad events, and needs no RevenueCat account. The [Android SDK guide](https://up.vocostar.com/docs/sdks/android) has the details.

Register the class with `android:name=".MainApplication"` in the manifest. RevenueCat's [Android guide](https://www.revenuecat.com/docs/getting-started/installation/android) also says to set the purchasing Activity's `launchMode` to `standard` or `singleTop`, so a purchase is not canceled when the customer must authenticate in another app.

**Self-hosting?** Set `Purchases.proxyURL` to your own server before `configure`, and set `EntitlementVerificationMode.DISABLED`, because your server signs its responses with its own key. The [Android SDK guide](https://up.vocostar.com/docs/sdks/android) shows the code.

**Already ship the RevenueCat SDK?** You can keep it. Set `Purchases.proxyURL` to `https://up.vocostar.com` before `configure`, set `EntitlementVerificationMode.DISABLED`, and call `syncPurchases()` once after the update. Purchases, customer info and offerings then go to FullRevenue. RevenueCat's Android SDK still sends diagnostics, paywall events and ad events to RevenueCat's hosts, even with a proxy URL. The FullRevenue SDK sends them to FullRevenue. Its Kotlin packages are the same, so swapping it in is a dependency change. [Connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app) shows the code, and [Migrate from RevenueCat](https://up.vocostar.com/migrate-from-revenuecat) gives the order of steps.

## Step 6: Offerings, purchase, restore and entitlement check<a class="h-anchor" href="#step-6-offerings-purchase-restore-and-entitlement-check" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-6-offerings-purchase-restore-and-entitlement-check}

These are the SDK's coroutine helpers.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> android.app.Activity</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.PurchaseParams</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.Purchases</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.PurchasesTransactionException</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.awaitCustomerInfo</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.awaitOfferings</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.awaitPurchase</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> com.revenuecat.purchases.restorePurchasesWith</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">suspend</span><span style="color:var(--code-keyword)"> fun</span><span style="color:var(--code-function)"> isPro</span><span style="color:var(--code-fg)">(): </span><span style="color:var(--code-type)">Boolean</span><span style="color:var(--code-punct)"> =</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    Purchases.sharedInstance.</span><span style="color:var(--code-function)">awaitCustomerInfo</span><span style="color:var(--code-fg)">().entitlements[</span><span style="color:var(--code-string)">"pro"</span><span style="color:var(--code-fg)">]?.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">suspend</span><span style="color:var(--code-keyword)"> fun</span><span style="color:var(--code-function)"> buyFirstPackage</span><span style="color:var(--code-fg)">(activity: </span><span style="color:var(--code-type)">Activity</span><span style="color:var(--code-fg)">): </span><span style="color:var(--code-type)">Boolean</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    val</span><span style="color:var(--code-fg)"> offerings </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases.sharedInstance.</span><span style="color:var(--code-function)">awaitOfferings</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    val</span><span style="color:var(--code-fg)"> pkg </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings.current?.availablePackages?.</span><span style="color:var(--code-function)">firstOrNull</span><span style="color:var(--code-fg)">() ?: </span><span style="color:var(--code-keyword)">return</span><span style="color:var(--code-constant)"> false</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-fg)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        val</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases.sharedInstance.</span><span style="color:var(--code-function)">awaitPurchase</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">            PurchaseParams.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(activity, pkg).</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        result.customerInfo.entitlements[</span><span style="color:var(--code-string)">"pro"</span><span style="color:var(--code-fg)">]?.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    } </span><span style="color:var(--code-keyword)">catch</span><span style="color:var(--code-fg)"> (e: </span><span style="color:var(--code-type)">PurchasesTransactionException</span><span style="color:var(--code-fg)">) {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        if</span><span style="color:var(--code-fg)"> (e.userCancelled) </span><span style="color:var(--code-constant)">false</span><span style="color:var(--code-keyword)"> else</span><span style="color:var(--code-keyword)"> throw</span><span style="color:var(--code-fg)"> e</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">fun</span><span style="color:var(--code-function)"> restore</span><span style="color:var(--code-fg)">(onDone: (</span><span style="color:var(--code-type)">Boolean</span><span style="color:var(--code-fg)">) -> </span><span style="color:var(--code-type)">Unit</span><span style="color:var(--code-fg)">) {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    Purchases.sharedInstance.</span><span style="color:var(--code-function)">restorePurchasesWith</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        onError </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> { </span><span style="color:var(--code-function)">onDone</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-constant)">false</span><span style="color:var(--code-fg)">) },</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        onSuccess </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> { info </span><span style="color:var(--code-keyword)">-></span><span style="color:var(--code-function)"> onDone</span><span style="color:var(--code-fg)">(info.entitlements[</span><span style="color:var(--code-string)">"pro"</span><span style="color:var(--code-fg)">]?.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-fg)">) },</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">}</span></span></code></pre></div>

Call `buyFirstPackage` from a coroutine in your Compose screen or ViewModel, with the current Activity. In your UI, show `pkg.product.title` and `pkg.product.price.formatted` on the button, and add a **Restore purchases** button that calls `restore`.

What happens on the server: the SDK posts the Google purchase token to `POST /v1/receipts`. FullRevenue reads the purchase from the Play Developer API, acknowledges it and answers with customer info. From then on RTDN keeps the state current.

## Step 7: Test<a class="h-anchor" href="#step-7-test" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-7-test}

1. In Play Console, add testers under **Setup, License testing**, and publish the app to an **internal test** track.
2. Install the app from the track on a device with a tester account.
3. Configure the SDK with the `goog_` key and buy. Google marks the purchase as a test purchase, and FullRevenue records it as sandbox. Test subscriptions renew every few minutes.
4. Check that the RTDN status reads **Ready**, and that the customer appears in the dashboard with an active `pro` entitlement.
5. For a quick check with no Google account, use a FullRevenue Test Store app and its `test_` key in a debug build. Test Store keys stop the app in a release build on purpose.

Before you ship, run a purchase with a license tester and check that it reaches the customer page and your webhooks. See [sandbox testing](https://up.vocostar.com/docs/guides/sandbox-testing).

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
<td>Check says "works but cannot see this app yet"</td>
<td>Play Console permissions take time</td>
<td>Wait up to 36 hours</td>
</tr>
<tr>
<td>Purchase retries and never completes</td>
<td>No service account on the app (503, code 7101)</td>
<td>Upload the JSON key</td>
</tr>
<tr>
<td>Test message does not arrive</td>
<td>Publisher role missing on the topic, or the push URL is wrong</td>
<td>Grant the role, copy the URL again. See <a href="https://up.vocostar.com/docs/help/store-notifications-not-arriving">notifications not arriving</a></td>
</tr>
<tr>
<td>Domain restriction error in Cloud</td>
<td>Domain Restricted Sharing blocks the Google account</td>
<td>Override the constraint on the project</td>
</tr>
<tr>
<td>Purchase refunded after three days</td>
<td>The purchase was never acknowledged</td>
<td>Keep the service account working so FullRevenue acknowledges it</td>
</tr>
<tr>
<td>Entitlement inactive after purchase</td>
<td>Product not attached to <code>pro</code> or the ID is not <code>subscriptionId:basePlanId</code></td>
<td>Fix the product ID and attachment</td>
</tr>
</tbody>
</table></div>

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. [Create an account](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.
2. Add a Google Play app, upload the service account key and click **Check credentials**.
3. Create the Pub/Sub topic and push subscription with FullRevenue's URL, then send the test message.
4. Create the product, the `pro` entitlement and the `default` offering.
5. Add `com.revenuecat.purchases:purchases:10.23.3` and configure it with your `goog_` key.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup)

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Do I need a backend for Google Play subscriptions?<a class="h-anchor" href="#do-i-need-a-backend-for-google-play-subscriptions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-backend-for-google-play-subscriptions}

Google recommends verifying purchases on a secure backend, and acknowledging them there, so a purchase is not refunded when the customer never reopens the app. A hosted or self-hosted backend such as FullRevenue does that without code from you.

### What are real-time developer notifications?<a class="h-anchor" href="#what-are-real-time-developer-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-are-real-time-developer-notifications}

They are Pub/Sub messages that Google Play sends when a subscription changes: renewal, cancellation, grace period, hold, refund. The message is a signal, and your backend then reads the full state from the Google Play Developer API.

### Which API verifies a Google Play subscription?<a class="h-anchor" href="#which-api-verifies-a-google-play-subscription" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-api-verifies-a-google-play-subscription}

`purchases.subscriptionsv2.get`. Google marks the older `purchases.subscriptions` resource deprecated and points to `SubscriptionPurchaseV2` instead. See [Server-side receipt validation](https://up.vocostar.com/blog/server-side-receipt-validation).

### What does the service account need?<a class="h-anchor" href="#what-does-the-service-account-need" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-the-service-account-need}

Access to the Google Play Android Developer API in Google Cloud, plus Play Console permissions for financial data and for managing orders and subscriptions. FullRevenue also lists View app information.

### Can I use the same FullRevenue offering on iOS and Android?<a class="h-anchor" href="#can-i-use-the-same-fullrevenue-offering-on-ios-and-android" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-use-the-same-fullrevenue-offering-on-ios-and-android}

Yes. A package holds one product per app, so one offering can hold your App Store product and your Google Play product.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
