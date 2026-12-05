+++
title = "App Store Server Notifications V2: setup and notification types"
description = "Set up App Store Server Notifications V2, verify the signed payload, and learn every notificationType and subtype Apple sends and how FullRevenue handles each."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "app-store-server-notifications-v2"
path = "/blog/app-store-server-notifications-v2"
active_nav = "/blog"
og_type = "article"
image = "og/blog/app-store-server-notifications-v2.png"
image_width = 1200
image_height = 630
image_alt = "App Store Server Notifications V2: setup and notification types"
modified = "2026-11-23"
+++


# App Store Server Notifications V2: setup and notification types {#app-store-server-notifications-v2-setup-and-notification-types}

App Store Server Notifications V2 are HTTPS POST requests that Apple sends to your server when something changes in a customer's purchase: a new subscription, a renewal, a failed payment, a refund. Each body holds one field, `signedPayload`, a JSON Web Signature that you verify and decode. You set one production URL and one optional sandbox URL in App Store Connect, answer HTTP 200 to every verified notification, and read the `notificationType` and `subtype` to decide what the customer may use.

![Structure of a V2 body: a signed payload containing notificationType, subtype and a data object with signed transaction info and signed renewal info](/blog/assets/app-store-server-notifications-v2/cover.svg)

Sources are Apple's [App Store Server Notifications documentation](https://developer.apple.com/documentation/appstoreservernotifications), read on October 1, 2026.

## What you need<a class="h-anchor" href="#what-you-need" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-you-need}

- A public HTTPS endpoint. Apple's [setup guide](https://developer.apple.com/documentation/appstoreservernotifications/enabling-app-store-server-notifications) says your server must support TLS 1.2 or later.
- Access to App Store Connect with the Account Holder, Admin, App Manager or Marketing role (per Apple's [help page](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/enter-server-urls-for-app-store-server-notifications)).
- An In-App Purchase key if you also call the App Store Server API. See [Server-side receipt validation](https://up.vocostar.com/blog/server-side-receipt-validation).
- Either your own code to verify and apply notifications, or a backend that does it, such as FullRevenue.

## Step 1: Choose the URL<a class="h-anchor" href="#step-1-choose-the-url" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-choose-the-url}

Pick an HTTPS URL for production, and optionally a second for the sandbox. You can use the same URL for both. If you add a port, Apple requires 443 or a value of 1024 or higher.

With FullRevenue, the URL is generated for you per app: `https://up.vocostar.com/v1/notifications/apple/{app_id}` on Cloud, or the same path on your own server.

If your firewall uses an allow list, add Apple's subnet `17.0.0.0/8`. Apple says it applies to both sandbox and production.

## Step 2: Set it in App Store Connect<a class="h-anchor" href="#step-2-set-it-in-app-store-connect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-set-it-in-app-store-connect}

Per Apple's [help page](https://developer.apple.com/help/app-store-connect/configure-in-app-purchase-settings/enter-server-urls-for-app-store-server-notifications):

1. Open your app, then **App Information**, then **App Store Server Notifications** under General Information.
2. Under **Production Server URL**, click **Set Up URL**, enter the URL, choose **Version 2** and click **Save**.
3. Do the same under **Sandbox Server URL**.

Apple's notes: if you give only a production URL, the App Store sends both environments there. If you give only a sandbox URL, nothing arrives in production. Version 1 is marked deprecated, and Apple says to use V2 for new implementations. Sandbox metadata changes can take up to an hour to appear.

## Step 3: Send a test notification<a class="h-anchor" href="#step-3-send-a-test-notification" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-send-a-test-notification}

Apple's App Store Server API can send a test to your URL. Call **Request a Test Notification**, then use the returned `testNotificationToken` with **Get Test Notification Status** to see how your server answered. The `TEST` notification arrives in V2 format whichever version you configured.

Apple's open-source [Node library](https://github.com/apple/app-store-server-library-node) shows the call:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="typescript"><code><span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> client </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> new</span><span style="color:var(--code-function)"> AppStoreServerAPIClient</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">encodedKey</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> keyId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> issuerId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> bundleId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">SANDBOX</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">await</span><span style="color:var(--code-fg)"> client</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">requestTestNotification</span><span style="color:var(--code-punct)">()</span></span></code></pre></div>

With FullRevenue, the app page shows **Ready** after the first valid notification, test or real. See [store notifications not arriving](https://up.vocostar.com/docs/help/store-notifications-not-arriving) if it does not.

## Step 4: Verify and decode the payload<a class="h-anchor" href="#step-4-verify-and-decode-the-payload" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-4-verify-and-decode-the-payload}

Apple's [`responseBodyV2`](https://developer.apple.com/documentation/appstoreservernotifications/responsebodyv2) page describes the format. The body is JSON with one key:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">signedPayload</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">eyJhbGciOiJFUzI1NiIsIng1YyI6WyJ...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }</span></span></code></pre></div>

To read it, you split the JWS, Base64URL-decode the payload and validate the signature with the algorithm named in the header. The decoded payload holds `notificationType`, `subtype` and a `data` object. When present, `data.signedTransactionInfo` and `data.signedRenewalInfo` are themselves signed JWS strings that you verify the same way. Never act on a notification you did not verify.

Apple's library does this for you. In Node:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="typescript"><code><span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> verifier </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> new</span><span style="color:var(--code-function)"> SignedDataVerifier</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">appleRootCAs</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">PRODUCTION</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> bundleId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> appAppleId</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> notification </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> verifier</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">verifyAndDecodeNotification</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">signedPayload</span><span style="color:var(--code-punct)">)</span></span></code></pre></div>

Apple's library page lists the same functions in Swift, Java, Python and Node, plus `verifyAndDecodeTransaction` and `verifyAndDecodeRenewalInfo`. The first argument is Apple's root certificates from its PKI site.

Also check that the `bundleId` in the payload is yours, and that the environment matches the URL that received it.

## Step 5: Answer correctly<a class="h-anchor" href="#step-5-answer-correctly" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-5-answer-correctly}

Apple's [response rules](https://developer.apple.com/documentation/appstoreservernotifications/responding-to-app-store-server-notifications):

- HTTP **200** to **206** means success.
- HTTP **40x** or **50x** makes the App Store retry.
- All other codes count as unsuccessful.

![Timeline of Apple's retry schedule for version 2 notifications: a first attempt, then retries at 1, 12, 24, 48 and 72 hours after the previous attempt](/blog/assets/app-store-server-notifications-v2/retry-schedule.svg)

After a failure, V2 retries five times, at 1, 12, 24, 48 and 72 hours after the previous attempt. Retries are production-only: the sandbox tries once. If your server was down, call **Get Notification History**, which returns notifications for the past 180 days (30 in the sandbox). You can always rebuild state with **Get Transaction History** and **Get All Subscription Statuses**.

Do the real work after you answer. Verify, store the raw body, return 200, then process from a queue. A slow handler that times out looks like a failure and causes retries and duplicates. Deduplicate on `notificationUUID`.

## Every notification type<a class="h-anchor" href="#every-notification-type" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#every-notification-type}

Apple's [`notificationType`](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype) page defines these values. The last column says what FullRevenue does with each.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>notificationType</th>
<th>Subtypes</th>
<th>Apple's meaning</th>
<th>FullRevenue</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>SUBSCRIBED</code></td>
<td><code>INITIAL_BUY</code>, <code>RESUBSCRIBE</code></td>
<td>The customer subscribed for the first time, or resubscribed</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>DID_RENEW</code></td>
<td>none, <code>BILLING_RECOVERY</code></td>
<td>The subscription renewed, or recovered from a failed renewal</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>DID_FAIL_TO_RENEW</code></td>
<td>none, <code>GRACE_PERIOD</code></td>
<td>A renewal failed due to a billing issue and billing retry began. With <code>GRACE_PERIOD</code>, keep giving access</td>
<td>Applies it, records a billing issue</td>
</tr>
<tr>
<td><code>GRACE_PERIOD_EXPIRED</code></td>
<td>none</td>
<td>The grace period ended without renewing, so access can end</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>DID_CHANGE_RENEWAL_STATUS</code></td>
<td><code>AUTO_RENEW_ENABLED</code>, <code>AUTO_RENEW_DISABLED</code></td>
<td>The customer turned auto-renew on or off, or the App Store did after a refund request</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>DID_CHANGE_RENEWAL_PREF</code></td>
<td><code>UPGRADE</code>, <code>DOWNGRADE</code>, none</td>
<td>The customer changed plans. Upgrades take effect now, downgrades at the next renewal, empty means a downgrade was cancelled</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>EXPIRED</code></td>
<td><code>VOLUNTARY</code>, <code>BILLING_RETRY</code>, <code>PRICE_INCREASE</code>, <code>PRODUCT_NOT_FOR_SALE</code>, none</td>
<td>The subscription expired, for the reason in the subtype</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>OFFER_REDEEMED</code></td>
<td><code>UPGRADE</code>, <code>DOWNGRADE</code>, none</td>
<td>A customer with an active subscription redeemed an offer</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>ONE_TIME_CHARGE</code></td>
<td>none</td>
<td>The customer bought a consumable, non-consumable or non-renewing subscription</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>PRICE_INCREASE</code></td>
<td><code>PENDING</code>, <code>ACCEPTED</code></td>
<td>The customer was told about a price increase</td>
<td>Applies it, records consent state</td>
</tr>
<tr>
<td><code>REFUND</code></td>
<td>none</td>
<td>The App Store refunded a transaction</td>
<td>Applies it, records the refund</td>
</tr>
<tr>
<td><code>REFUND_DECLINED</code></td>
<td>none</td>
<td>The App Store declined a refund request</td>
<td>Records the outcome for Refund Control</td>
</tr>
<tr>
<td><code>REFUND_REVERSED</code></td>
<td>none</td>
<td>Apple reversed a granted refund after a dispute. Reinstate access</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>CONSUMPTION_REQUEST</code></td>
<td>none</td>
<td>The customer asked for a refund and Apple wants consumption data. Answer within 12 hours</td>
<td>Answers it with Refund Control</td>
</tr>
<tr>
<td><code>REVOKE</code></td>
<td>none</td>
<td>A Family Sharing entitlement is no longer available through sharing</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>RENEWAL_EXTENDED</code></td>
<td>none</td>
<td>The App Store extended one subscription's renewal date</td>
<td>Applies it</td>
</tr>
<tr>
<td><code>RENEWAL_EXTENSION</code></td>
<td><code>SUMMARY</code>, <code>FAILURE</code></td>
<td>Progress of a mass extension you requested</td>
<td>Stores and acknowledges it</td>
</tr>
<tr>
<td><code>RESCIND_CONSENT</code></td>
<td>none</td>
<td>A parent or guardian withdrew consent for a child's app use</td>
<td>Stores and acknowledges it</td>
</tr>
<tr>
<td><code>EXTERNAL_PURCHASE_TOKEN</code></td>
<td><code>CREATED</code>, <code>ACTIVE_TOKEN_REMINDER</code>, <code>UNREPORTED</code></td>
<td>For apps that report external purchase tokens</td>
<td>Stores and acknowledges it</td>
</tr>
<tr>
<td><code>TEST</code></td>
<td>none</td>
<td>Sent when you call Request a Test Notification</td>
<td>Marks setup health ready</td>
</tr>
<tr>
<td><code>METADATA_UPDATE</code>, <code>MIGRATION</code>, <code>PRICE_CHANGE</code></td>
<td>none</td>
<td>Only for apps that use the Advanced Commerce API</td>
<td>Stores and acknowledges it</td>
</tr>
</tbody>
</table></div>

Apple groups the same events by what happened in its [life-cycle tables](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype). The patterns you will meet most:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What happened</th>
<th>notificationType and subtype</th>
</tr>
</thead>
<tbody>
<tr>
<td>First subscription in a group</td>
<td><code>SUBSCRIBED</code> / <code>INITIAL_BUY</code></td>
</tr>
<tr>
<td>Customer comes back after expiry, with or without an offer</td>
<td><code>SUBSCRIBED</code> / <code>RESUBSCRIBE</code></td>
</tr>
<tr>
<td>Customer cancels in Settings</td>
<td><code>DID_CHANGE_RENEWAL_STATUS</code> / <code>AUTO_RENEW_DISABLED</code></td>
</tr>
<tr>
<td>Renewal payment fails, grace period on</td>
<td><code>DID_FAIL_TO_RENEW</code> / <code>GRACE_PERIOD</code></td>
</tr>
<tr>
<td>Renewal fails, no grace period</td>
<td><code>DID_FAIL_TO_RENEW</code> with no subtype</td>
</tr>
<tr>
<td>Retry succeeds</td>
<td><code>DID_RENEW</code> / <code>BILLING_RECOVERY</code></td>
</tr>
<tr>
<td>Billing retry ends</td>
<td><code>EXPIRED</code> / <code>BILLING_RETRY</code></td>
</tr>
<tr>
<td>Customer lets it lapse</td>
<td><code>EXPIRED</code> / <code>VOLUNTARY</code></td>
</tr>
<tr>
<td>Apple refunds the purchase</td>
<td><code>REFUND</code></td>
</tr>
</tbody>
</table></div>

Apple says that after a billing failure the App Store keeps retrying for 60 days, or until the customer fixes the problem or cancels.

## How FullRevenue handles each notification<a class="h-anchor" href="#how-fullrevenue-handles-each-notification" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-fullrevenue-handles-each-notification}

FullRevenue's endpoint, `POST /v1/notifications/apple/{app_id}`, does this for every request:

1. It stores the raw body first, so nothing is lost.
2. It verifies the JWS chain against Apple's root certificate.
3. It checks the bundle ID, and your Apple app ID if you set one. A wrong bundle gets **400**, which shows as failed in App Store Connect.
4. For a state-changing type, it updates the subscription, then compares the old and new state and records events such as `RENEWAL`, `CANCELLATION` or `BILLING_ISSUE`. Your webhooks get them, in RevenueCat's format.
5. It answers **200**, including for notifications about purchases it has never seen. Those are stored, and applied only when **Track new purchases from server-to-server notifications** is on.
6. It answers **500** only when it fails itself, so Apple retries.

`EXPIRATION` comes from a background job, not from Apple's `EXPIRED`, so access ends at the right time even when a notification is late. See [subscriptions and events](https://up.vocostar.com/docs/concepts/subscriptions-and-events) for which change gives which event.

## Forwarding during a migration<a class="h-anchor" href="#forwarding-during-a-migration" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#forwarding-during-a-migration}

App Store Connect holds one production URL per app, so only one system can receive Apple's notifications directly. If you move from RevenueCat to FullRevenue, point Apple at FullRevenue and let it forward each notification to RevenueCat. Apple's [enabling guide](https://developer.apple.com/documentation/appstoreservernotifications/enabling-app-store-server-notifications) describes the single-URL setup.

![Apple sends one notification to FullRevenue, which applies it, sends webhooks to your backend, and forwards the exact body to RevenueCat](/blog/assets/app-store-server-notifications-v2/forwarding.svg)

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_store":{"notification_forward_url":"https://&#x3C;your RevenueCat App Store notification URL>"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

FullRevenue copies the exact body, byte for byte, with a 10-second timeout, in the background, so a slow receiver never delays Apple. The last forward's HTTP status shows on the app page. The [dual-run guide](https://up.vocostar.com/docs/migrate/dual-run) has the rest, and the [migration post](https://up.vocostar.com/blog/migrating-from-revenuecat-without-data-loss) gives the full order. Forwarding was tested with a test URL. It has not yet run against RevenueCat's real notification endpoints.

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
<td>Nothing arrives in the sandbox</td>
<td>Only a production URL set, or the sandbox URL points elsewhere</td>
<td>Set the Sandbox Server URL too</td>
</tr>
<tr>
<td>Nothing arrives at all</td>
<td>Endpoint not public HTTPS, or TLS older than 1.2</td>
<td>Check the certificate and the firewall (allow <code>17.0.0.0/8</code>)</td>
</tr>
<tr>
<td>App Store Connect shows failures</td>
<td>Your server answered something other than 2xx</td>
<td>Return 200 for verified notifications</td>
</tr>
<tr>
<td>400 from FullRevenue, "notification is for bundle id X"</td>
<td>A different app's bundle ID</td>
<td>Use one URL per app</td>
</tr>
<tr>
<td>Notification stored, access unchanged</td>
<td>A purchase FullRevenue has not seen</td>
<td>Turn on <code>track_new_purchases</code>, or let the app sync</td>
</tr>
<tr>
<td>Signature fails</td>
<td>Wrong root certificates or clock</td>
<td>Use Apple's PKI roots and sync your clock</td>
</tr>
</tbody>
</table></div>

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. [Create an account](https://up.vocostar.com/signup) and add an App Store app with your bundle ID.
2. Upload the In-App Purchase key (`.p8`, Key ID, Issuer ID).
3. Copy the notification URL and set it for production and sandbox in App Store Connect, as Version 2.
4. Request a test notification and wait for **Ready**.
5. Add a webhook under **Integrations, Webhooks** to hear about each change in your backend.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup)

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is the difference between App Store Server Notifications V1 and V2?<a class="h-anchor" href="#what-is-the-difference-between-app-store-server-notifications-v1-and-v2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-difference-between-app-store-server-notifications-v1-and-v2}

V1 sends a plain JSON body with a receipt and is deprecated. V2 sends a signed JWS, `signedPayload`, with a notification type, a subtype and signed transaction and renewal info. Apple says to use V2 for new implementations.

### How many times does Apple retry a failed notification?<a class="h-anchor" href="#how-many-times-does-apple-retry-a-failed-notification" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-many-times-does-apple-retry-a-failed-notification}

For V2, five times, at 1, 12, 24, 48 and 72 hours after the previous attempt, in production only. The sandbox makes one attempt. Apple's Get Notification History endpoint covers the last 180 days.

### What should my endpoint return?<a class="h-anchor" href="#what-should-my-endpoint-return" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-should-my-endpoint-return}

HTTP 200, or any code from 200 to 206, when you verified and accepted the notification. A 40x or 50x makes Apple retry.

### Do I still need the App Store Server API if I use notifications?<a class="h-anchor" href="#do-i-still-need-the-app-store-server-api-if-i-use-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-still-need-the-app-store-server-api-if-i-use-notifications}

Yes, for recovery and history. Notifications tell you about changes, and the API lets you read the current truth, fetch missed notifications and test your endpoint.

### Can two systems receive the same notification?<a class="h-anchor" href="#can-two-systems-receive-the-same-notification" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-two-systems-receive-the-same-notification}

Not directly, because App Store Connect holds one production URL per app. Receive in one system and forward the exact body to the other. FullRevenue does this with `notification_forward_url`.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
