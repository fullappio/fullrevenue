+++
title = "Why are store notifications not arriving? | FullRevenue Docs"
description = "Check notification_status in setup health. Most failures are a wrong URL, a bundle ID or package name mismatch, Pub/Sub push auth, or purchases FullRevenue has never seen."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "store-notifications-not-arriving"
path = "/docs/help/store-notifications-not-arriving"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Why are store notifications not arriving? {#why-are-store-notifications-not-arriving}

Start with the app's `notification_status` in setup health. It tells you whether nothing has arrived (`waiting`), something arrived but none of it counted (`received`), the newest one failed (`failing`), or all is well (`ready`). The usual causes are a wrong URL in App Store Connect or Pub/Sub, a bundle ID or package name that does not match the app, a Pub/Sub push token FullRevenue rejects, or notifications about purchases FullRevenue has never seen.

## Read the status<a class="h-anchor" href="#read-the-status" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#read-the-status}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-string)">  https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/setup_health</span></span></code></pre></div>

Each app in `apps` carries these fields. The dashboard shows the same on the app page.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>Meaning</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>notification_url</code></td>
<td>The URL to give the store: <code>/v1/notifications/apple/{app_id}</code> or <code>/v1/notifications/google/{app_id}</code></td>
</tr>
<tr>
<td><code>notification_status</code></td>
<td><code>ready</code>, <code>failing</code>, <code>received</code> or <code>waiting</code> (below)</td>
</tr>
<tr>
<td><code>last_notification_at</code></td>
<td>The last time a notification was processed for a purchase FullRevenue knows, or was the store's test message</td>
</tr>
<tr>
<td><code>last_notification_received_at</code></td>
<td>The last time anything arrived</td>
</tr>
<tr>
<td><code>last_notification_error</code></td>
<td>The newest failure: <code>at</code>, <code>type</code> and <code>message</code></td>
</tr>
<tr>
<td><code>rejected_requests</code></td>
<td>Requests that failed authentication in the last 24 hours: <code>last_24h</code> (a count) and <code>last</code> (<code>at</code> and <code>message</code>). They never change <code>notification_status</code> (below)</td>
</tr>
</tbody>
</table></div>

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th><code>notification_status</code></th>
<th>What it means</th>
<th>What to do</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>waiting</code></td>
<td>Nothing has ever arrived for this app</td>
<td>Check the URL in the store console, and that the server is reachable from the internet over HTTPS</td>
</tr>
<tr>
<td><code>received</code></td>
<td>Notifications arrive, but none was for a purchase FullRevenue knows</td>
<td>Normal before the first purchase. Send the store's test notification, or turn on <code>track_new_purchases</code> (below)</td>
</tr>
<tr>
<td><code>failing</code></td>
<td>The newest notification failed, and no later one succeeded</td>
<td>Read <code>last_notification_error.message</code></td>
</tr>
<tr>
<td><code>ready</code></td>
<td>A notification was processed for a known purchase, or was the store's test message</td>
<td>Nothing</td>
</tr>
</tbody>
</table></div>

Only a notification the store really sent can turn the status `failing`: one with a valid signature (Apple's JWS, Stripe-Signature, Paddle-Signature, Roku's JWS, Samsung's JWT with the IAP public key saved, an SNS signature from the app's topic, or a Pub/Sub push token when `pubsub_audience` is set), or one FullRevenue itself failed to process. A request without a valid signature is a **rejected request**: FullRevenue answers 4xx, keeps it under `rejected_requests` and on the app page ("N rejected requests in the last 24 hours"), and leaves the status alone, because anyone who knows an app ID can post to its URL. Each app keeps at most 30 rejected requests per IP address (or IPv6 /64) and 300 in all per 10 minutes, and rejected requests are deleted after 7 days.

Some setups cannot tell who sent a message, so there a message FullRevenue cannot use (unreadable data, another package, a purchase token, receipt, transaction or purchase the store does not know) is a rejected request too:
- Google Play without both `pubsub_audience` and `pubsub_service_account` (anyone can get a Google-signed token for any audience from their own Google Cloud project, so only the service account ties a push to yours).
- Amazon without `sns_topic_arn` saved (the topic FullRevenue pins from the first message could be anyone's).
- Roku pushes for a channel that is not saved as `roku_channel_id` on one of the project's Roku apps (Roku signs every developer's pushes with one key).
- Galaxy Store without the IAP public key.

Save those settings to have such messages count as failures. An App Store payload Apple signed for another app (another bundle ID or Apple app ID) is a rejected request too.

The logic is in [`notification-health.ts`](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/routes/v2/notification-health.ts).

## Send a test notification<a class="h-anchor" href="#send-a-test-notification" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#send-a-test-notification}
- **App Store:** use **Request a Test Notification** from the App Store Server API ([Apple docs](https://developer.apple.com/documentation/appstoreserverapi/request-a-test-notification)). A valid test turns the app `ready`.
- **Google Play:** click **Send Test Message** where you set up real-time developer notifications in Play Console ([Google docs](https://developer.android.com/google/play/billing/getting-ready)). The test message turns the app `ready`.

## Causes and fixes<a class="h-anchor" href="#causes-and-fixes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#causes-and-fixes}
1. **The URL is wrong or unreachable.** Copy `notification_url` exactly. It must be the public HTTPS address of your server. Behind a proxy, FullRevenue builds it from `X-Forwarded-Host` and `X-Forwarded-Proto`.
2. **App Store Connect only has the production URL.** Sandbox purchases need the same URL in the **Sandbox Server URL** field, and the version must be **Version 2** notifications. See [Connect the App Store](/docs/guides/app-store).
3. **The bundle ID does not match.** FullRevenue answers 400 and counts a rejected request: "The notification is for bundle id X, not Y." Fix `bundle_id` on the app, or point this bundle's notifications at the right app ID.
4. **The Apple app ID does not match.** If the app has an `app_apple_id` credential, production notifications for another Apple app ID are refused with 400.
5. **The package name does not match.** FullRevenue answers 200 so Pub/Sub stops redelivering, and records "package X does not match the app's Y". With Pub/Sub push authentication on (`pubsub_audience` and `pubsub_service_account`), the status turns `failing`; otherwise the message is a rejected request. Fix `package_name`, or use a separate topic per app.
6. **Pub/Sub push authentication fails.** If the app has the `pubsub_audience` credential, every push must carry a Google-signed token for that audience, and, when `pubsub_service_account` is set, from that service account. A missing or wrong token gets HTTP 401 with code 7224. Turn on authentication on the push subscription with the same audience and service account ([Google docs](https://cloud.google.com/pubsub/docs/authenticate-push-subscriptions)), or remove `pubsub_audience`.
7. **The purchases are unknown to FullRevenue.** A notification for a purchase no app has posted to `/v1/receipts` is stored but not applied, and the status stays `received`. This is normal in a dual run until users open the app. To create those purchases from notifications, set `track_new_purchases`:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_store":{"track_new_purchases":true}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>Use <code>play_store</code> instead of <code>app_store</code> for a Google Play app. For the App Store, the purchase lands on the customer named by the transaction's <code>appAccountToken</code> when it matches one. Otherwise it lands on a new anonymous customer until the app posts it. 8. <strong>Google cannot be reached with the service account.</strong> Google notifications only carry a purchase token, so FullRevenue reads the purchase from the Play Developer API. A missing or rejected service account makes each notification fail with 500 and Pub/Sub retries it. See <a href="/docs/guides/google-play">Connect Google Play</a>.

## What FullRevenue answers, and why<a class="h-anchor" href="#what-fullrevenue-answers-and-why" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-fullrevenue-answers-and-why}
The stores redeliver anything that is not a 2xx. FullRevenue answers so that a store retries only what could succeed later.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store</th>
<th>Answer</th>
<th>When</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store</td>
<td>200 <code>{"ok":true}</code></td>
<td>The payload verified, including notifications for purchases FullRevenue does not track</td>
</tr>
<tr>
<td>App Store</td>
<td>400</td>
<td>A rejected request: not JSON, no <code>signedPayload</code>, a bad signature, or a payload for another bundle ID or Apple app ID. Also a notification for this app whose transaction cannot be used (the status turns <code>failing</code>)</td>
</tr>
<tr>
<td>App Store</td>
<td>404</td>
<td>No App Store app has this ID</td>
</tr>
<tr>
<td>App Store</td>
<td>500</td>
<td>FullRevenue itself failed; Apple retries</td>
</tr>
<tr>
<td>Google Play</td>
<td>200 with <code>status</code></td>
<td><code>processed</code>, <code>unknown_purchase</code>, <code>ignored</code> (unreadable data or another package), <code>invalid_token</code> or <code>duplicate</code></td>
</tr>
<tr>
<td>Google Play</td>
<td>400, code 7000</td>
<td>The body is not a Pub/Sub push message</td>
</tr>
<tr>
<td>Google Play</td>
<td>401, code 7224</td>
<td>The Pub/Sub push token is missing or invalid (a rejected request)</td>
</tr>
<tr>
<td>Google Play</td>
<td>404</td>
<td>No Google Play app has this ID</td>
</tr>
<tr>
<td>Google Play</td>
<td>500 or 503</td>
<td>A temporary failure at FullRevenue or Google; Pub/Sub retries</td>
</tr>
<tr>
<td>Any store but Google Play</td>
<td>429</td>
<td>More than 30 rejected requests from one IP address (or IPv6 /64) for this app in 10 minutes, or 300 for the app from all addresses. Past the limit they are not kept. Google Play gets its usual answer instead, so Pub/Sub does not redeliver</td>
</tr>
</tbody>
</table></div>

Every notification is stored before it is processed, so you can see it even when it failed. Rejected requests are stored apart, within the limit above. During a dual run, FullRevenue also copies the exact body to the app's `notification_forward_url`. `last_forward` in `GET /v2/projects/{project_id}/apps/{app_id}/store_settings` shows the last forward's HTTP status, where 0 means no answer within 10 seconds. See [Dual run](/docs/migrate/dual-run).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Connect the App Store](/docs/guides/app-store)
- [Connect Google Play](/docs/guides/google-play)
- [Why is my entitlement not active?](/docs/help/entitlement-not-active)
