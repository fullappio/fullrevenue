+++
title = "Billing grace period and account hold: recover failed renewals"
description = "How Apple and Google handle a failed renewal: grace period, billing retry and account hold. See both timelines, the events to watch and how to keep subscribers."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "billing-grace-period-and-retry"
path = "/blog/billing-grace-period-and-retry"
active_nav = "/blog"
og_type = "article"
image = "og/blog/billing-grace-period-and-retry.png"
image_width = 1200
image_height = 630
image_alt = "Billing grace period and account hold: recover failed renewals"
modified = "2026-11-23"
+++


# Billing grace period and account hold: recover failed renewals {#billing-grace-period-and-account-hold-recover-failed-renewals}

When a renewal charge fails, neither store cancels the subscription at once. Apple retries for up to 60 days and lets you turn on a billing grace period of 3, 16 or 28 days where the customer keeps access. Google Play runs a grace period, then an account hold where access stops, and by default the two together last 60 days. Customers who lose a subscription to a failed card are called involuntary churn, and a short setup recovers many of them.

This post explains each store's timeline, the notifications that tell your server what happened, how to keep access right in your app, and how to test it. Sources are Apple, Google and RevenueCat docs, checked in October 2026.

![Two timelines over 60 days: on Apple a 16-day grace period with access then billing retry without access, on Google Play a 7-day grace period then a 53-day account hold](/blog/assets/billing-grace-period-and-retry/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Apple.** A failed renewal puts the subscription in billing retry, and the App Store tries to collect for up to 60 days ([Apple](https://developer.apple.com/documentation/storekit/reducing-involuntary-subscriber-churn)).
- **Apple grace period.** Optional, set per app, 3, 16 or 28 days. A weekly subscription gets 6 days at most. The customer keeps full access during it ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/enable-billing-grace-period-for-auto-renewable-subscriptions)).
- **Google grace period.** On by default for auto-renewing base plans. You can change its length or turn it off ([Android Developers](https://developer.android.com/google/play/billing/lifecycle/subscriptions)).
- **Google account hold.** Starts after the grace period and removes access. The default length is 60 days minus the grace period ([Google](https://support.google.com/googleplay/android-developer/answer/16631229)).
- **Recovery.** Fix inside Apple's grace period and nothing is interrupted. Fix later and the billing date moves to the recovery date. Google behaves the same way for account hold.

## What is involuntary churn?<a class="h-anchor" href="#what-is-involuntary-churn" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-involuntary-churn}

Apple defines it as subscribers who do not intend to leave but whose subscription fails to renew, usually because of a billing issue. Because it has nothing to do with customer satisfaction, Apple suggests designing for it with a grace period, in-app prompts, or both ([Apple](https://developer.apple.com/documentation/storekit/reducing-involuntary-subscriber-churn)). Common causes are an expired card or a low balance.

## How long does each store keep trying?<a class="h-anchor" href="#how-long-does-each-store-keep-trying" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-long-does-each-store-keep-trying}

![Three timelines over 60 days: payment fixed inside the grace period keeps the renewal date, fixed after grace moves the billing date, never fixed means the subscription expires](/blog/assets/billing-grace-period-and-retry/recovery-paths.svg)

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>App Store</th>
<th>Google Play</th>
</tr>
</thead>
<tbody>
<tr>
<td>Access during grace</td>
<td>Yes, if you turn grace on</td>
<td>Yes, on by default</td>
</tr>
<tr>
<td>Grace length</td>
<td>3, 16 or 28 days (6 for weekly)</td>
<td>You choose. A 0-day setting still waits at least 1 day, silently</td>
</tr>
<tr>
<td>After grace</td>
<td>Billing retry continues, no access</td>
<td>Account hold, no access</td>
</tr>
<tr>
<td>Total recovery window</td>
<td>Up to 60 days</td>
<td>Grace plus hold. Default hold is 60 days minus grace</td>
</tr>
<tr>
<td>Billing date after recovery in grace</td>
<td>Unchanged</td>
<td>Unchanged</td>
</tr>
<tr>
<td>Billing date after later recovery</td>
<td>Moves to the recovery date</td>
<td>Moves to the recovery date</td>
</tr>
<tr>
<td>System prompt to the user</td>
<td>iOS 16.4 and later show a payment sheet at app launch</td>
<td>A snackbar when you call the In-App Messaging API</td>
</tr>
</tbody>
</table></div>

Sources: [Apple](https://developer.apple.com/documentation/storekit/reducing-involuntary-subscriber-churn), [Apple App Store Connect help](https://developer.apple.com/help/app-store-connect/manage-subscriptions/enable-billing-grace-period-for-auto-renewable-subscriptions), [Apple subscriptions](https://developer.apple.com/app-store/subscriptions/), [Android Developers](https://developer.android.com/google/play/billing/lifecycle/subscriptions) and [Google Play Help](https://support.google.com/googleplay/android-developer/answer/16631229).

Two Apple details worth knowing. The grace period is applied when the billing error happens and cannot change for that customer afterward. And it does not apply to monthly subscriptions with a 12-month commitment. Apple also notes that if a subscription is recovered within 60 days, the days of paid service resume from the recovery date, which protects the one-year count for the 85% proceeds rate ([Apple](https://developer.apple.com/app-store/subscriptions/)).

Two Google details. The default account hold was raised on December 1, 2025 from 30 days to an automatically calculated value, and Google tells developers to read the state from the API instead of assuming a static number ([Google Play Help](https://support.google.com/googleplay/android-developer/answer/16631229)). And a "silent" grace period of up to a day keeps the subscription in the active state with no notification, so a notification may not arrive on the day the charge fails.

## How do I turn on the grace period?<a class="h-anchor" href="#how-do-i-turn-on-the-grace-period" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-turn-on-the-grace-period}

**On Apple.** In App Store Connect open your app, then **Subscriptions**, then **Billing Grace Period**, and click **Set Up Billing Grace Period**. Pick 3, 16 or 28 days. It applies to every subscription in the app, not to single products ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/enable-billing-grace-period-for-auto-renewable-subscriptions)). Apple recommends turning it on in the sandbox first, testing, then turning on production. You can apply it to all renewals, or only to existing paid renewals ([Apple](https://developer.apple.com/app-store/subscriptions/)).

**On Google Play.** Each auto-renewing base plan has Grace period and Account hold settings in Play Console. Google warns that a length below the default can reduce the number of recovered subscriptions ([Android Developers](https://developer.android.com/google/play/billing/lifecycle/subscriptions)).

## Which notifications tell my server what happened?<a class="h-anchor" href="#which-notifications-tell-my-server-what-happened" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-notifications-tell-my-server-what-happened}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>State</th>
<th>App Store Server Notifications V2</th>
<th>Google Play real-time notification</th>
<th>FullRevenue status</th>
</tr>
</thead>
<tbody>
<tr>
<td>Renewal fails, grace on</td>
<td><code>DID_FAIL_TO_RENEW</code> with subtype <code>GRACE_PERIOD</code></td>
<td><code>SUBSCRIPTION_IN_GRACE_PERIOD</code></td>
<td><code>in_grace_period</code></td>
</tr>
<tr>
<td>Grace ends, still retrying</td>
<td><code>GRACE_PERIOD_EXPIRED</code></td>
<td><code>SUBSCRIPTION_ON_HOLD</code></td>
<td><code>in_billing_retry</code></td>
</tr>
<tr>
<td>Payment recovered</td>
<td><code>DID_RENEW</code> with subtype <code>BILLING_RECOVERY</code></td>
<td><code>SUBSCRIPTION_RENEWED</code> or <code>SUBSCRIPTION_RECOVERED</code></td>
<td><code>active</code></td>
</tr>
<tr>
<td>Recovery fails</td>
<td><code>EXPIRED</code> with subtype <code>BILLING_RETRY</code></td>
<td><code>SUBSCRIPTION_EXPIRED</code></td>
<td><code>expired</code></td>
</tr>
</tbody>
</table></div>

Apple's notification list is on its [notificationType page](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype). Google's states and notifications are in its [subscription lifecycle guide](https://developer.android.com/google/play/billing/lifecycle/subscriptions), which also says to call `purchases.subscriptionsv2.get` when a notification arrives, because it is the source of truth. FullRevenue's statuses are from its [subscription lifecycle reference](https://up.vocostar.com/docs/concepts/subscriptions-and-events).

## How should my app treat a customer in a billing problem?<a class="h-anchor" href="#how-should-my-app-treat-a-customer-in-a-billing-problem" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-should-my-app-treat-a-customer-in-a-billing-problem}

Treat grace as paid access and retry or hold as no access. Apple's `Transaction.currentEntitlements` includes subscriptions in the `subscribed` and `inGracePeriod` states, and leaves out `inBillingRetryPeriod`, `expired` and `revoked` ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)). On Android, `queryPurchasesAsync` still returns purchases in grace and stops returning them during account hold ([Android Developers](https://developer.android.com/google/play/billing/lifecycle/subscriptions)). A server-backed SDK gives you the same rule through entitlements. RevenueCat's SDK keeps a subscription in grace active, and it says the subscription is considered cancelled but not expired until the grace period ends ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/how-grace-periods-work)).

Then ask the customer to fix the payment method. With StoreKit 2 you can read the grace state and show a banner:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> statuses </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> product.subscription</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.status </span><span style="color:var(--code-punct)">??</span><span style="color:var(--code-fg)"> []</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">for</span><span style="color:var(--code-fg)"> status </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> statuses </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    guard</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> renewal</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> status.renewalInfo </span><span style="color:var(--code-keyword)">else</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> continue</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-fg)"> status.state </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-fg)"> .inGracePeriod, </span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> end </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> renewal.gracePeriodExpirationDate </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        showPaymentBanner</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">until</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> end</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-comment);font-style:italic"> // link to https://apps.apple.com/account/billing</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Apple's own deep link to the billing page is `https://apps.apple.com/account/billing` on iOS and macOS. Starting in iOS 16.4, a failed renewal also makes the system show a payment sheet when the app launches, and you can delay or suppress it with StoreKit messages ([Apple](https://developer.apple.com/app-store/subscriptions/)). On Android, call the In-App Messaging API when the app opens, and link to `https://play.google.com/store/account/subscriptions?sku=<product>&package=<package>` ([Android Developers](https://developer.android.com/google/play/billing/subscriptions)).

## How do I test grace and retry?<a class="h-anchor" href="#how-do-i-test-grace-and-retry" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-test-grace-and-retry}

- **Xcode.** In a StoreKit test session, set `shouldEnterBillingRetryOnRenewal` and `billingGracePeriodIsEnabled` to `true`, and call `resolveIssueForTransaction(identifier:)` to simulate the fix ([Apple](https://developer.apple.com/documentation/storekittest/sktestsession/billinggraceperiodisenabled)).
- **Google Play.** Play Billing Lab, with a license tester account, moves a test subscription into grace or account hold in one click. Test grace lasts 5 minutes and test account hold 10 minutes ([Android Developers](https://developer.android.com/google/play/billing/test)).
- **No store.** FullRevenue's Test Store has a `billing_issue` scenario with 7 days of grace. See [testing in-app purchases](/blog/sandbox-testing-in-app-purchases).

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue reads each store's state and gives you one status per subscription and one webhook event.

1. Connect the store: the [App Store guide](https://up.vocostar.com/docs/guides/app-store) (In-App Purchase key and notification URL) and the [Google Play guide](https://up.vocostar.com/docs/guides/google-play) (service account and Pub/Sub push). Without notifications you learn about a failure only when the app next opens.
2. Add a webhook. A failed renewal sends `BILLING_ISSUE` with `grace_period_expiration_at_ms`, then `CANCELLATION` because the subscription will not renew, as in the Test Store's `billing_issue` scenario. A recovery sends `RENEWAL`, and a lost customer gets `EXPIRATION` ([webhook events](https://up.vocostar.com/docs/api/webhook-events)).
3. Send `BILLING_ISSUE` to your email or push tool. FullRevenue's integrations, such as [Braze](https://up.vocostar.com/integrations/braze), [Customer.io](https://up.vocostar.com/integrations/customer-io) and [OneSignal](https://up.vocostar.com/integrations/onesignal), get every event a webhook gets.
4. Check one customer in the API. `status` is `in_grace_period` or `in_billing_retry`, and `gives_access` says whether to give access:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/customers/user_1/subscriptions</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic"># ... "status": "in_grace_period", "gives_access": true, "auto_renewal_status": "will_renew" ...</span></span></code></pre></div>

Track the result on the [churn rate chart](https://up.vocostar.com/charts/churn-rate) and the [subscription status chart](https://up.vocostar.com/charts/subscription-status). The stores' paths are tested against mocked Apple and Google APIs, and a real run in each sandbox is still pending, so test with real sandbox accounts first.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. See also the [webhooks feature page](https://up.vocostar.com/features/webhooks).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Should I enable a billing grace period?<a class="h-anchor" href="#should-i-enable-a-billing-grace-period" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-enable-a-billing-grace-period}

Yes. Apple says a grace period gives subscribers uninterrupted service and avoids losing days of paid service and revenue if Apple recovers the payment in time ([Apple](https://developer.apple.com/documentation/storekit/reducing-involuntary-subscriber-churn)). On Google Play it is on by default, and shortening it can reduce recovered subscriptions.

### How long does Apple retry a failed renewal?<a class="h-anchor" href="#how-long-does-apple-retry-a-failed-renewal" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-long-does-apple-retry-a-failed-renewal}

Up to 60 days. The grace period, if you enable it, sits at the start of that window ([Apple](https://developer.apple.com/documentation/storekit/product/subscriptioninfo/renewalinfo/graceperiodexpirationdate)).

### What is account hold on Google Play?<a class="h-anchor" href="#what-is-account-hold-on-google-play" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-account-hold-on-google-play}

It is the period after any grace period when Google still retries the payment but the user must not have access. If the hold ends with the payment unresolved, the subscription expires ([Google Play Help](https://support.google.com/googleplay/android-developer/answer/12154973)).

### Does a recovered subscriber keep the original renewal date?<a class="h-anchor" href="#does-a-recovered-subscriber-keep-the-original-renewal-date" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-a-recovered-subscriber-keep-the-original-renewal-date}

If the payment is fixed inside the grace period, yes on both stores. If it is fixed after the grace period, the billing date moves to the date of recovery ([Apple](https://developer.apple.com/documentation/storekit/reducing-involuntary-subscriber-churn), [Android Developers](https://developer.android.com/google/play/billing/lifecycle/subscriptions)).

### Can I email customers whose payment failed?<a class="h-anchor" href="#can-i-email-customers-whose-payment-failed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-email-customers-whose-payment-failed}

Yes. Use the billing-issue event from your server, since both stores also show their own prompts. FullRevenue sends `BILLING_ISSUE` to webhooks and email tools, and the event includes when grace ends.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
