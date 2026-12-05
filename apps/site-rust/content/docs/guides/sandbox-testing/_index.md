+++
title = "Sandbox testing | FullRevenue Docs"
description = "Real store test purchases work against FullRevenue once the app's store credentials and notifications are set up."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "sandbox-testing"
path = "/docs/guides/sandbox-testing"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I test with App Store sandbox, StoreKit in Xcode and Google Play testers? {#how-do-i-test-with-app-store-sandbox-storekit-in-xcode-and-google-play-testers}

Store test purchases work against FullRevenue the same way they work in production: set up the app's [App Store](/docs/guides/app-store) or [Google Play](/docs/guides/google-play) credentials and notifications first. FullRevenue reads the environment from the store, so these purchases are marked **sandbox**, unlock entitlements and send webhooks with `environment: SANDBOX`. For quick tests without any store account, use the [Test Store](/docs/guides/test-store) instead.

**Status (2026-10-03):** a real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02: Apple's purchase sheet, Apple's notification into FullRevenue, an `INITIAL_PURCHASE` webhook, access unlocked in the app. Google Play's code path passes its tests against a copy of Google's API; no real Play sandbox purchase has run end to end yet. Tell us what you find in a [GitHub issue](https://github.com/fullappio/fullrevenue/issues).

## App Store sandbox and TestFlight<a class="h-anchor" href="#app-store-sandbox-and-testflight" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#app-store-sandbox-and-testflight}
1. Create a sandbox tester in App Store Connect (**Users and Access → Sandbox**), and sign in with it on the device under **Settings → App Store → Sandbox Account**. TestFlight builds use sandbox purchases too.
2. Configure the SDK with the app's `appl_` key and your FullRevenue proxy URL.
3. Buy. The SDK posts the StoreKit 2 signed transaction; FullRevenue verifies Apple's signature and, with the In-App Purchase key, reads the history from Apple's sandbox environment.
4. Sandbox subscriptions renew fast (a month lasts minutes), so renewals, expirations and their notifications arrive quickly. Point App Store Connect's **Sandbox Server URL** at the same notification URL as production.

## StoreKit testing in Xcode<a class="h-anchor" href="#storekit-testing-in-xcode" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#storekit-testing-in-xcode}
Purchases made with a StoreKit configuration file in Xcode are signed by Xcode, not Apple, so FullRevenue refuses them unless the app holds Xcode's certificate:

1. In Xcode, open the `.storekit` file and choose **Editor → Save Public Certificate**.
2. Save the certificate on the app as `xcode_certificate` (PEM or base64 DER), in the dashboard under **More settings → StoreKit testing in Xcode**, or with the API:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APP_ID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> "$(</span><span style="color:var(--code-function)">jq</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-constant)"> --rawfile</span><span style="color:var(--code-string)"> cert StoreKitTestCertificate.pem </span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">{app_store: {xcode_certificate: $cert}}</span><span style="color:var(--code-punct)">')"</span></span></code></pre></div><ol start="3"> <li>Buy in the simulator. FullRevenue trusts the local transactions and does not call Apple for them.</li> </ol>

## Google Play license testers<a class="h-anchor" href="#google-play-license-testers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-play-license-testers}
1. In Play Console, add testers under **Setup → License testing**, and publish the app to an internal test track.
2. Configure the SDK with the app's `goog_` key and your proxy URL, and install the build from the test track.
3. Buy with a tester account. Google marks the purchase as a test purchase, and FullRevenue records it as sandbox. Test subscriptions renew every few minutes.
4. Pub/Sub notifications for test purchases arrive at the same push endpoint as real ones.

## Check what happened<a class="h-anchor" href="#check-what-happened" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#check-what-happened}
- The customer's page in the dashboard shows each purchase with its environment and events.
- `GET /v2/projects/{project_id}/customers/{customer_id}/subscriptions?environment=sandbox`
- `GET /v2/projects/{project_id}/events?environment=sandbox`
- `GET /v2/projects/{project_id}/metrics/overview?environment=sandbox`

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Sandbox and production](/docs/concepts/sandbox)
- [How do I test purchases without real money?](/docs/help/test-sandbox-purchases)
- [Test Store](/docs/guides/test-store)
