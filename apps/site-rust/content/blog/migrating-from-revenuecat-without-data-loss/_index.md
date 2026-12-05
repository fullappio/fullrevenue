+++
title = "Migrating from RevenueCat without losing a subscriber | FullRevenue"
description = "The safe order for moving to FullRevenue: import customers and keep your public keys, forward store notifications to run both systems, verify, then switch with an app\u2026"
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "migrating-from-revenuecat-without-data-loss"
path = "/blog/migrating-from-revenuecat-without-data-loss"
active_nav = "/blog"
og_type = "article"
image = "og/blog/migrating-from-revenuecat-without-data-loss.png"
image_width = 1200
image_height = 630
image_alt = "Migrating from RevenueCat without losing a subscriber | FullRevenue"
modified = "2026-11-23"
+++


# Migrating from RevenueCat without losing a subscriber {#migrating-from-revenuecat-without-losing-a-subscriber}

A safe migration never has a moment when a paying customer lacks access. With FullRevenue you get there in five steps: **import** your RevenueCat project, **keep the public keys** your apps already ship, **run both systems side by side** by forwarding store notifications, **verify** that they agree, and then **switch** with an app update that sets the proxy URL. RevenueCat keeps working the whole time, so you can stop at any step.

Rehearse everything below on a copy of your project first, then run both systems side by side before you switch live customers.

## Step 1: import the project<a class="h-anchor" href="#step-1-import-the-project" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-import-the-project}
The importer reads your RevenueCat project through RevenueCat's REST API v2 with a read-only secret key, and writes to your FullRevenue server through its REST API. It runs on your machine, so your keys and data never pass through anyone else.

It is on npm as `fullrevenue`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-constant)"> --from-revenuecat</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --rc-key</span><span style="color:var(--code-string)"> sk_...</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span><span style="color:var(--code-constant)"> --to-key</span><span style="color:var(--code-string)"> sk_...</span><span style="color:var(--code-constant)"> --dry-run</span></span></code></pre></div>

Drop `--dry-run` to write.

What comes over:
- **The catalog**: apps, products, entitlements and the products attached to them, offerings with their metadata and the current flag, and packages.
- **Customers**: IDs, aliases, attributes, subscriptions with their store transactions, and one-time purchases.
- **Dates**: first-seen dates and original purchase dates, so your cohorts stay honest.

What does not come over: paywalls, targeting rules, experiments and virtual currency balances. Refunded subscriptions import as expired, because RevenueCat's API does not expose the refund. RevenueCat Billing subscriptions keep their access, but their renewals stay with RevenueCat.

The import is **quiet**: it sends no webhooks and records no lifecycle events, so your backend does not see thousands of fake `INITIAL_PURCHASE` events. Pass `--emit-events` if you want them. It is also **resumable and idempotent**. A state file tracks progress, so a stopped run carries on where it stopped, and a second run changes nothing that is already right. That makes the same command your incremental sync during the side-by-side run.

The importer makes about five RevenueCat API calls per customer, and when RevenueCat answers 429 it waits for the time in `Retry-After`. A large project takes hours, not minutes, so start it early. `--concurrency`, `--limit` for a trial run, and `--json` for a machine-readable report are there when you need them.

## Step 2: keep the public keys you already ship<a class="h-anchor" href="#step-2-keep-the-public-keys-you-already-ship" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-keep-the-public-keys-you-already-ship}
Your app binaries contain RevenueCat public keys such as `appl_...` and `goog_...`. By default the importer sets each FullRevenue app's public key to the same value, through `POST /v2/projects/{project_id}/import/apps/{app_id}/public_key`. Public keys are public by design, so this is safe.

The result: the app update that switches to FullRevenue changes only the proxy URL, and not the key. Pass `--no-public-keys` if you would rather issue new keys.

## Step 3: fill in the Google purchase tokens<a class="h-anchor" href="#step-3-fill-in-the-google-purchase-tokens" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-fill-in-the-google-purchase-tokens}
Apple purchases carry an original transaction ID that both systems share, and FullRevenue confirms it with Apple when the app's in-app purchase key is set. Google is harder: RevenueCat's API exposes Google **order IDs**, not the **purchase tokens** that Google's API needs.

FullRevenue fills them in from four places:
1. **Google's orders API.** When the Play app's service account is set, the server looks up the token for each imported order ID during the import.
2. **A token file.** If you have the tokens, pass `--google-tokens tokens.csv`, with a `purchase_token` column plus `order_id`, or `app_user_id` and `product_id`.
3. **Renewal notifications.** Each Google notification carries the token and upgrades the imported record.
4. **One `syncPurchases()` in the app.** The SDK posts the device's tokens.

Until a token arrives, a subscription waits under the key `needs_token_refresh:<order id>`. The customer keeps the access that was imported. Check what is left with `GET /v2/projects/{project_id}/import/status`, which counts `needs_token_refresh` per app.

## Step 4: run both systems side by side<a class="h-anchor" href="#step-4-run-both-systems-side-by-side" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-4-run-both-systems-side-by-side}
Now make both systems hear about every renewal, cancellation and refund. Point the stores at FullRevenue, and let FullRevenue forward each notification to RevenueCat:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/apps/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">APP_ID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_store":{"notification_forward_url":"https://&#x3C;your RevenueCat App Store notification URL>"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

Use `play_store` for a Google Play app. In the dashboard, the same setting is on the app page, under **Forward notifications to RevenueCat or your own server**. Then set FullRevenue's notification URL in App Store Connect, both production and sandbox, and on the Pub/Sub push subscription.

For each notification, FullRevenue stores it, applies it, and copies the exact body to the forward URL. The forward runs in the background with a 10-second timeout, so a slow RevenueCat never delays Apple or Google. The last forward's HTTP status is shown on the app's store settings. For Google you can instead add a second push subscription on the same Pub/Sub topic, so each system gets its own copy.

Turn on **Track new purchases from server-to-server notifications** too (the `track_new_purchases` credential). Without it, a notification about a purchase FullRevenue has never seen is stored but not applied. During a dual run, people keep buying through RevenueCat, so you want FullRevenue to pick those purchases up.

Run the importer again from time to time. It picks up customers and purchases created in RevenueCat since the last run.

## Step 5: verify, then switch<a class="h-anchor" href="#step-5-verify-then-switch" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-5-verify-then-switch}
Compare the two systems customer by customer:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-constant)"> --filter</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> cli</span><span style="color:var(--code-string)"> import</span><span style="color:var(--code-string)"> verify</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --rc-key</span><span style="color:var(--code-string)"> sk_...</span><span style="color:var(--code-constant)"> --rc-project</span><span style="color:var(--code-string)"> proj...</span><span style="color:var(--code-constant)"> --to</span><span style="color:var(--code-string)"> https://fullrevenue.example.com</span><span style="color:var(--code-constant)"> --to-key</span><span style="color:var(--code-string)"> sk_...</span></span></code></pre></div>

It compares each customer's active entitlements, their expiry dates and the number of subscriptions that give access, plus totals. It exits with 0 when everything matches and 1 when it finds differences, so you can run it in CI. Re-run the import, then verify again, until the differences you see are ones you understand.

Then ship the app update. The change is the proxy URL, set before `configure`, and turning off the SDK's response-signature check:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Point the SDK at your FullRevenue server; nothing else in the app changes.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">string</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://fullrevenue.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)!</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Configuration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  .</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">entitlementVerificationMode</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .disabled</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-punct)">())</span></span></code></pre></div>

Users on older versions keep talking to RevenueCat, and the forwarded notifications keep RevenueCat correct for them. Point your backend's webhook handler at FullRevenue's webhooks: the payload has the same shape, and FullRevenue adds an HMAC signature header you should verify. When nearly all active users run the new version, stop forwarding and turn RevenueCat off. `fullrevenue-cli import plan` prints these cutover steps with your own app IDs and URLs.

## The short version<a class="h-anchor" href="#the-short-version" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-version}
1. Import with a dry run, then for real.
2. Keep your public keys.
3. Let Google tokens fill in.
4. Forward notifications and track new purchases.
5. Verify, ship the proxy URL, wait for adoption, then turn RevenueCat off.

The full guides are in [Migrate from RevenueCat](/docs/migrate), with the [importer](/docs/migrate/importer), the [dual run](/docs/migrate/dual-run) and the [cutover checklist](/docs/migrate/cutover-checklist).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
