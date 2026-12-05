+++
title = "How do I fix common FullRevenue problems? | FullRevenue Docs"
description = "A symptom-to-fix list for the SDK, receipts, store notifications, webhooks, the dashboard and self-hosting, with the cause of each."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "troubleshooting"
path = "/docs/help/troubleshooting"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I fix common FullRevenue problems? {#how-do-i-fix-common-fullrevenue-problems}

Find your symptom below; each row gives the cause and the fix. Most problems come from one of three places: the SDK is not pointed at your server, a key or ID does not match the app, or the server cannot reach, or be reached by, the store or your backend. Always read the error's `message` and the server log first. FullRevenue writes the cause into both.

## SDK<a class="h-anchor" href="#sdk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sdk}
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
<td>Requests still go to RevenueCat</td>
<td>The proxy URL is set after <code>configure</code>, or not at all</td>
<td>Set the proxy URL before <code>configure</code>. See the <a href="/docs/sdks">SDK guides</a></td>
</tr>
<tr>
<td>Every call fails with HTTP 401, code 7225</td>
<td>The public key is wrong, belongs to another server, or has a typo</td>
<td>Copy the app's key from the app page, or <code>GET /v2/projects/{project_id}/apps/{app_id}/public_api_keys</code></td>
</tr>
<tr>
<td>Logs say entitlement verification FAILED</td>
<td>The stock SDK checks RevenueCat's signing key</td>
<td>Turn verification off. See <a href="/docs/help/signature-verification-failed">signature verification</a></td>
</tr>
<tr>
<td>Offerings are empty</td>
<td>No offering is marked current, or its packages point at products of another app</td>
<td>Mark an offering current and add this app's products to its packages. See <a href="/docs/concepts/offerings-and-packages">Offerings and packages</a></td>
</tr>
<tr>
<td>iOS says "No base price found for product" with a <code>test_</code> key</td>
<td>The server was built before the 2026-09-30 Test Store fix</td>
<td>Rebuild the server from the current source. See <a href="/docs/help/known-issues">Known issues</a></td>
</tr>
<tr>
<td>Web purchases with an <code>rcb_</code> key fail</td>
<td>RevenueCat Billing is not supported</td>
<td>Sell on the web with FullRevenue's hosted checkout on your Stripe account (<a href="/docs/guides/web-billing">web billing</a>), or test with a Test Store (<code>test_</code>) key</td>
</tr>
<tr>
<td>An Android emulator cannot reach <code>http://localhost:8787</code></td>
<td><code>localhost</code> is the emulator itself</td>
<td>Use <code>http://10.0.2.2:8787</code></td>
</tr>
<tr>
<td>Android needs HTTPS</td>
<td>Android blocks cleartext HTTP by default</td>
<td>Use HTTPS, or allow cleartext for your dev host in the network security config</td>
</tr>
</tbody>
</table></div>

## Receipts and access<a class="h-anchor" href="#receipts-and-access" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#receipts-and-access}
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
<td>Purchase succeeds in the store, but the entitlement is not active</td>
<td>Product not attached, wrong app user ID, or the post failed</td>
<td>See <a href="/docs/help/entitlement-not-active">Why is my entitlement not active?</a></td>
</tr>
<tr>
<td><code>/v1/receipts</code> answers 400, code 7103</td>
<td>The receipt cannot be verified, or is for another bundle ID or package name</td>
<td>See <a href="/docs/help/receipt-errors-4xx-vs-5xx">4xx or 5xx</a></td>
</tr>
<tr>
<td><code>/v1/receipts</code> answers 500, code 7234</td>
<td>A StoreKit 1 receipt, and no App Store in-app purchase key</td>
<td>Add the key. See <a href="/docs/guides/app-store">Connect the App Store</a></td>
</tr>
<tr>
<td><code>/v1/receipts</code> answers 503, code 7101</td>
<td>Apple or Google failed, or the Google service account is wrong</td>
<td>Run <strong>Verify credentials</strong> on the app page. The SDK retries on its own</td>
</tr>
<tr>
<td><code>/v1/receipts</code> answers 400, code 7662</td>
<td>The app is a RevenueCat Billing app</td>
<td>Not supported. Use App Store, Mac App Store, Google Play, Amazon Appstore, Stripe, Paddle, Roku, Galaxy Store or Test Store</td>
</tr>
<tr>
<td>Restore fails with 7102</td>
<td>Another user owns the purchase and the transfer behaviour forbids moving it</td>
<td>See <a href="/docs/help/restore-purchases">How do I restore purchases?</a></td>
</tr>
<tr>
<td>Xcode StoreKit test purchases fail with 7103</td>
<td>Xcode signs them with its own certificate</td>
<td>Add the <code>xcode_certificate</code> credential. See <a href="/docs/help/test-sandbox-purchases">Test purchases</a></td>
</tr>
</tbody>
</table></div>

## Store notifications<a class="h-anchor" href="#store-notifications" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#store-notifications}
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
<td><code>notification_status</code> stays <code>waiting</code></td>
<td>The store has the wrong URL, or cannot reach your server</td>
<td>Copy <code>notification_url</code> from setup health into App Store Connect or the Pub/Sub push subscription</td>
</tr>
<tr>
<td>Status stays <code>received</code></td>
<td>Notifications arrive only for purchases FullRevenue does not know</td>
<td>Normal before the first purchase. Send a test notification, or set <code>track_new_purchases</code></td>
</tr>
<tr>
<td>Status is <code>failing</code> with a bundle ID or package name message</td>
<td>The app's <code>bundle_id</code> or <code>package_name</code> does not match the store</td>
<td>Fix it on the app</td>
</tr>
<tr>
<td>Google pushes get 401, code 7224</td>
<td><code>pubsub_audience</code> is set, and the push has no valid token</td>
<td>Turn on push authentication with the same audience, or remove the credential</td>
</tr>
</tbody>
</table></div>

Details: [Why are store notifications not arriving?](/docs/help/store-notifications-not-arriving)

## Webhooks<a class="h-anchor" href="#webhooks" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#webhooks}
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
<td>No deliveries in the log</td>
<td>A filter excludes the event, or the webhook was created after it</td>
<td>Check <code>environment</code>, <code>event_types</code> and <code>app_id</code></td>
</tr>
<tr>
<td>Deliveries <code>pending</code> or <code>failed</code></td>
<td>Your backend answered something other than 200, or took more than 60 seconds</td>
<td>Answer 200 fast. Retries follow after 5, 10, 20, 40 and 80 minutes</td>
</tr>
<tr>
<td>Signature check fails</td>
<td>Verifying parsed JSON instead of the raw body, or using another webhook's secret</td>
<td>Verify the raw body with this webhook's <code>whsec_</code> secret. See <a href="/docs/guides/webhooks">Webhooks</a></td>
</tr>
<tr>
<td>A self-hosted server cannot reach <code>localhost:3000</code></td>
<td><code>localhost</code> is the container itself</td>
<td>Use <code>http://host.docker.internal:3000</code></td>
</tr>
</tbody>
</table></div>

Details: [Why are webhooks not arriving?](/docs/help/webhooks-not-arriving)

## Dashboard<a class="h-anchor" href="#dashboard" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#dashboard}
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
<td><code>/</code> shows a small JSON document</td>
<td>The dashboard lives at <code>/login</code></td>
<td>Open <code>http://localhost:8787/login</code></td>
</tr>
<tr>
<td>You cannot sign in after a fresh start</td>
<td>The account is created by signing up or by the seed script</td>
<td>Sign up at <code>/signup</code>, or sign in as the email the seed script printed</td>
</tr>
<tr>
<td>You forgot your password, and no reset email arrives</td>
<td>The server has no <code>FULLREVENUE_SMTP_URL</code>, so emails go to the log</td>
<td>Copy the link from <code>docker compose logs fullrevenue</code>, or run <code>fullrevenue-cli admin reset-password &lt;email&gt;</code>. See <a href="/docs/help/forgot-password">I forgot my password</a></td>
</tr>
</tbody>
</table></div>

## Self-hosting<a class="h-anchor" href="#self-hosting" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#self-hosting}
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
<td><code>docker compose up</code> fails with "port is already allocated"</td>
<td>Something else uses port 8787</td>
<td>Set <code>FULLREVENUE_PORT=8797</code> in <code>.env</code>, then use that port in URLs and in <code>FR_URL</code> for the seed script</td>
</tr>
<tr>
<td>The server exits at start with a database error</td>
<td><code>DATABASE_URL</code> is wrong, or Postgres is not ready</td>
<td>Compose sets <code>DATABASE_URL</code> for you. Outside Compose, set it to a <code>postgres://</code> URL. Without it, the server uses an embedded database in <code>./.data/dev</code>, which is for development only</td>
</tr>
<tr>
<td>The server exits at start after an upgrade</td>
<td>A database migration failed. Migrations run every time the server starts, before it listens</td>
<td>Read the log line, fix the cause, restart. Restore your backup if you need to roll back. See <a href="/docs/guides/upgrades">Upgrades</a></td>
</tr>
<tr>
<td>Postgres rejects the password after you changed <code>POSTGRES_PASSWORD</code></td>
<td>The password is stored in the data volume at first start</td>
<td>Change it inside Postgres too with <code>ALTER USER</code>, or start over with <code>docker compose down -v</code>, which deletes all data</td>
</tr>
<tr>
<td><code>FULLREVENUE_SIGNING_KEY</code> seems ignored</td>
<td>The shipped <code>docker-compose.yml</code> passes only <code>DATABASE_URL</code> and <code>PORT</code> to the container</td>
<td>Add <code>FULLREVENUE_SIGNING_KEY: ${FULLREVENUE_SIGNING_KEY}</code> under the <code>fullrevenue</code> service's <code>environment</code></td>
</tr>
<tr>
<td>The server exits with "FULLREVENUE_SIGNING_KEY must be the base64 of a 32-byte Ed25519 private key seed"</td>
<td>The value is not a valid seed</td>
<td>Generate one with <code>pnpm tsx scripts/signing-keygen.ts</code></td>
</tr>
<tr>
<td><code>/.well-known/fullrevenue-signing-key</code> answers 404</td>
<td>No signing key is set</td>
<td>Set <code>FULLREVENUE_SIGNING_KEY</code>. See <a href="/docs/guides/trusted-entitlements">Trusted Entitlements</a></td>
</tr>
<tr>
<td>Expirations and webhooks happen late</td>
<td>They run in a background job every 30 seconds</td>
<td>Expected. Run one server container per database for now</td>
</tr>
</tbody>
</table></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Self-hosting](/docs/guides/self-hosting)
- [Going to production](/docs/guides/going-to-production)
- [Known issues](/docs/help/known-issues)
