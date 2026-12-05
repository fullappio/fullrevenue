+++
title = "How do I run FullRevenue and RevenueCat side by side? | FullRevenue Docs"
description = "Send store notifications to FullRevenue and let it forward the exact body to RevenueCat, turn on track_new_purchases, keep acting on RevenueCat's webhooks, and compare\u2026"
template = "doc-migrate.html"
sort_by = "none"

[extra]
section = "migrate"
slug = "dual-run"
path = "/docs/migrate/dual-run"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I run FullRevenue and RevenueCat side by side? {#how-do-i-run-fullrevenue-and-revenuecat-side-by-side}

Point the stores' server notifications at FullRevenue and set each app's forwarding URL to RevenueCat's notification URL. FullRevenue stores each notification, applies it, and copies the exact body to RevenueCat, so both stay current while old app versions still talk to RevenueCat. Turn on **Track new purchases from server-to-server notifications**, keep acting on RevenueCat's webhooks until cutover, and compare the two systems with `fullrevenue-cli import verify`.

## Why a dual run is needed<a class="h-anchor" href="#why-a-dual-run-is-needed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-a-dual-run-is-needed}
- App Store Connect accepts one production and one sandbox notification URL per app ([Apple's guide](https://developer.apple.com/documentation/appstoreservernotifications/enabling-app-store-server-notifications)), so only one system can receive Apple's notifications directly.
- Users on app versions from before your update keep calling RevenueCat. RevenueCat must keep seeing renewals, cancellations and refunds for them.
- Users on the new version call FullRevenue. FullRevenue must see the same store events.

## Forward App Store notifications<a class="h-anchor" href="#forward-app-store-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#forward-app-store-notifications}
1. Copy the app's notification URL from FullRevenue: the app's page in the dashboard, or `notification_url` in `GET /v2/projects/{project_id}/apps/{app_id}/store_settings`. It looks like `https://fullrevenue.example.com/v1/notifications/apple/{app_id}`.
2. Copy RevenueCat's App Store Server Notification URL from your RevenueCat app settings.
3. Set FullRevenue's forwarding URL to RevenueCat's. In the dashboard, it is the app page field **Forward notifications to RevenueCat or your own server**. With the API:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_store":{"notification_forward_url":"https://&#x3C;RevenueCat App Store notification URL>"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>Use <code>mac_app_store</code> for a Mac App Store app. Send <code>null</code> or <code>""</code> to turn forwarding off. 4. In App Store Connect → your app → <strong>App Information</strong> → <strong>App Store Server Notifications</strong>, set both the production and the sandbox URL to FullRevenue's notification URL, version 2. See <a href="/docs/guides/app-store">Connect the App Store</a>.

## Forward Google Play notifications<a class="h-anchor" href="#forward-google-play-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#forward-google-play-notifications}
Google Play publishes to one Pub/Sub topic ([Google's guide](https://developer.android.com/google/play/billing/getting-ready#configure-rtdn)), and a topic can have many push subscriptions ([Pub/Sub subscriptions](https://cloud.google.com/pubsub/docs/subscriber)).
- **If the topic is in your Google Cloud project**, add a second push subscription to FullRevenue's URL, `https://fullrevenue.example.com/v1/notifications/google/{app_id}`. RevenueCat's subscription keeps receiving every message, so nothing needs forwarding.
- **Otherwise**, point the push subscription at FullRevenue and set the forwarding URL to RevenueCat's Google notification URL, the same way as for Apple, with `play_store`:
  <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">-d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"play_store":{"notification_forward_url":"https://&#x3C;RevenueCat Google notification URL>"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

See [Connect Google Play](/docs/guides/google-play).

## How forwarding behaves<a class="h-anchor" href="#how-forwarding-behaves" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-forwarding-behaves}
- FullRevenue stores the raw notification first, then forwards the **exact body** with the same content type.
- Forwarding is fire-and-forget with a **10 second timeout**. It never delays the answer to Apple or Google.
- FullRevenue records the HTTP status of each forward, or `0` when there was no answer. The latest one is `last_forward` in `store_settings` and on the app page.
- A Google message that Pub/Sub redelivers is forwarded only the first time.
- Forwarding was verified end to end with a test URL: the body arrived byte for byte and the URL answered 200. It has not yet run against RevenueCat's real notification endpoints.

## Track new purchases from notifications<a class="h-anchor" href="#track-new-purchases-from-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#track-new-purchases-from-notifications}
Turn this on for each App Store and Google Play app during the dual run. It is the dashboard checkbox **Track new purchases from server-to-server notifications**, stored as `track_new_purchases`:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_store":{"track_new_purchases":true}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><ul> <li><strong>Off (default):</strong> a notification about a purchase FullRevenue has never seen is stored but not applied.</li> <li><strong>On:</strong> FullRevenue creates the subscription from the notification. For Apple it uses the transaction's <code>appAccountToken</code> as the app user id when there is one; otherwise the owner is a new anonymous customer until the app syncs.</li> </ul>

Customers you imported are already known, so their notifications apply either way. The setting matters for purchases made on old app versions after your last import.

## Keep your webhooks on RevenueCat until cutover<a class="h-anchor" href="#keep-your-webhooks-on-revenuecat-until-cutover" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#keep-your-webhooks-on-revenuecat-until-cutover}
- **Keep acting on RevenueCat's webhooks.** If FullRevenue sent webhooks to the same handler, your backend would process every purchase twice.
- To compare, create a FullRevenue webhook that points at a separate endpoint which **only logs**. FullRevenue uses RevenueCat's payload shape, `{ "api_version": "1.0", "event": { ... } }`, so the same parser works. Deduplicate on `event.id`.
- Imported history sends no webhooks, so the comparison endpoint sees only new events.
- Differences to expect are listed in [What differs from RevenueCat](/docs/migrate/what-differs#webhooks).

Webhook setup, signature checks and retries: [Webhooks](/docs/guides/webhooks).

## Re-import and compare<a class="h-anchor" href="#re-import-and-compare" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#re-import-and-compare}
Re-run the import while old app versions still call RevenueCat. It is idempotent, so a daily run is safe:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-constant)"> --from-revenuecat</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span></span>&#10;<span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-string)"> verify</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span></span></code></pre></div><p>Each command asks for the RevenueCat and FullRevenue secret keys and hides what you type. For a scheduled job, set <code>REVENUECAT_API_KEY</code> and <code>FULLREVENUE_API_KEY</code> from your secret store instead. <code>import verify</code> compares each customer's active entitlements, their expiry dates and how many subscriptions give access. It exits with <code>1</code> when anything differs. A difference that remains after a fresh import points to data the import could not bring over; the details are in <a href="/docs/migrate/importer#check-the-result-with-import-verify">The importer</a>.</p>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Migrate from RevenueCat](/docs/migrate)
- [Cutover checklist](/docs/migrate/cutover-checklist)
- [Store notifications not arriving](/docs/help/store-notifications-not-arriving)
- [Webhooks](/docs/guides/webhooks)
