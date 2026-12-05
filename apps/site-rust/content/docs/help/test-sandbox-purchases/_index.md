+++
title = "How do I test purchases without real money? | FullRevenue Docs"
description = "Use the Test Store for the fastest loop, then App Store sandbox, StoreKit testing in Xcode with the xcode_certificate credential, or Google Play license testers."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "test-sandbox-purchases"
path = "/docs/help/test-sandbox-purchases"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I test purchases without real money? {#how-do-i-test-purchases-without-real-money}

Start with the **Test Store**: it needs no App Store or Google Play account and works in seconds. Then test with each store's own sandbox: **App Store sandbox** accounts, **StoreKit testing in Xcode** (after you give FullRevenue Xcode's certificate), and **Google Play license testers**. FullRevenue marks all of these purchases as sandbox, so they stay out of your production numbers and webhooks carry `"environment": "SANDBOX"`.

> A real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02. Google Play support is tested against a copy of Google's API; no real Play sandbox purchase has run end to end yet (2026-10-03). Please report what you find.

## Test Store: no store account needed<a class="h-anchor" href="#test-store-no-store-account-needed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#test-store-no-store-account-needed}
1. Create an app with `type: test_store`, or run the [seed script](https://github.com/fullappio/fullrevenue).
2. Use its `test_` key as the SDK's API key and your server as the proxy URL.
3. Buy. The SDK shows a Test Store dialog and posts a `fetch_token` of the form `test_<ms>_<id>`.

You can also post a purchase yourself:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> http://localhost:8787/v1/receipts</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">TEST_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">{</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">app_user_id</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">user_1</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">,</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">fetch_token</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">test_</span><span style="color:var(--code-punct)">$(</span><span style="color:var(--code-function)">date</span><span style="color:var(--code-string)"> +%s</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-string)">000_demo</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">,</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">product_id</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">,</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">price</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:9.99,</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">currency</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">USD</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">}</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

To test what happens later in a subscription's life, simulate it with your secret key. `scenario` is one of `purchase`, `trial`, `trial_conversion`, `renewal`, `cancel`, `billing_issue`, `refund` or `expire`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> http://localhost:8787/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/test_purchases</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_user_id":"user_refund","product_id":"pro_monthly","scenario":"refund"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

The answer lists the events it produced, here `"event_types":["INITIAL_PURCHASE","CANCELLATION"]`, and your webhooks receive them. See [Test Store](/docs/guides/test-store).

Test Store runs work with the native SDKs too: the unmodified RevenueCat iOS SDK 5.92 on the iPhone simulator and Android SDK 10.24 on the Android emulator buy through the SDK's Test Store dialog against FullRevenue. purchases-js and React Native (Expo Go or web) work as well.

## App Store sandbox<a class="h-anchor" href="#app-store-sandbox" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#app-store-sandbox}
1. Connect the app: set its `bundle_id` and add the App Store in-app purchase key. See [Connect the App Store](/docs/guides/app-store).
2. Create a sandbox Apple account in App Store Connect ([Apple docs](https://developer.apple.com/documentation/storekit/testing-in-app-purchases-with-sandbox)).
3. Run a development or TestFlight build and buy with that account.

Sandbox transactions are signed by Apple, so FullRevenue verifies them like production ones and stores them with `is_sandbox: true`. Sandbox subscriptions renew on Apple's shortened schedule, and renewals reach FullRevenue through App Store Server Notifications. Put the notification URL in App Store Connect's **Sandbox Server URL** too. See [Why are store notifications not arriving?](/docs/help/store-notifications-not-arriving)

## StoreKit testing in Xcode<a class="h-anchor" href="#storekit-testing-in-xcode" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#storekit-testing-in-xcode}
Xcode signs local test transactions with its own certificate, not Apple's ([Apple docs](https://developer.apple.com/documentation/xcode/setting-up-storekit-testing-in-xcode)). FullRevenue refuses them with code 7103 until you give it that certificate:

1. Open your `.storekit` configuration file in Xcode and choose **Editor → Save Public Certificate**.
2. Store the certificate on the app as the `xcode_certificate` credential. PEM text or base64 DER both work:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-fg)">CERT</span><span style="color:var(--code-punct)">=$(</span><span style="color:var(--code-function)">base64</span><span style="color:var(--code-punct)"> &#x3C;</span><span style="color:var(--code-string)"> StoreKitTestCertificate.cer</span><span style="color:var(--code-punct)"> |</span><span style="color:var(--code-function)"> tr</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">\n</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> http://localhost:8787/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">{</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">app_store</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:{</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">xcode_certificate</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">:</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">CERT</span><span style="color:var(--code-constant)">\"</span><span style="color:var(--code-string)">}}</span><span style="color:var(--code-punct)">"</span></span></code></pre></div><ol start="3"> <li>Buy in the simulator. FullRevenue now accepts the local transactions.</li> </ol>

Use this only on a development server. Anyone with the certificate can sign transactions it will accept.

## Google Play license testers<a class="h-anchor" href="#google-play-license-testers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-play-license-testers}
1. Connect the app: set its `package_name` and add the service account. See [Connect Google Play](/docs/guides/google-play).
2. Add tester accounts under **License testing** in Play Console, and publish the app to an internal testing track ([Google docs](https://developer.android.com/google/play/billing/test)).
3. Install from the track and buy with a tester account. Google uses test cards and shortened renewal periods.

FullRevenue reads the purchase from the Play Developer API and acknowledges it. Google tells FullRevenue it is a test purchase, so it is stored as sandbox.

## Keep test purchases apart<a class="h-anchor" href="#keep-test-purchases-apart" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#keep-test-purchases-apart}
- Set `sandbox_transfer_behavior` on the project if testers share devices and you want restores to behave differently in sandbox. See [How do I restore purchases?](/docs/help/restore-purchases)
- Point a webhook at a staging backend with `environment: "sandbox"`, and your production webhook at `environment: "production"`. See [Webhooks](/docs/guides/webhooks).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Sandbox](/docs/concepts/sandbox)
- [Sandbox testing guide](/docs/guides/sandbox-testing)
- [Test Store](/docs/guides/test-store)
