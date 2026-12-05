+++
title = "Why does FullRevenue answer 4xx or 5xx to a receipt? | FullRevenue Docs"
description = "A 4xx tells the SDK the purchase is permanently bad, so it finishes the transaction for good. A 5xx means try again later, so the SDK keeps the transaction and retries."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "receipt-errors-4xx-vs-5xx"
path = "/docs/help/receipt-errors-4xx-vs-5xx"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Why does FullRevenue answer 4xx or 5xx to a receipt? {#why-does-fullrevenue-answer-4xx-or-5xx-to-a-receipt}

The HTTP status tells the SDK what to do with the store transaction. A **4xx** means the purchase can never be accepted, so the SDK finishes (or, on Android, stops retrying) the transaction for good. A **5xx** means FullRevenue or the store had a temporary problem, so the SDK keeps the transaction open and posts it again later. FullRevenue never answers 4xx for its own failures, so a server bug cannot make a paying customer lose a purchase.

The SDK side of this rule is in the SDKs' own source. In purchases-ios, a failed post is "finishable" only when the status is not a server error ([NetworkError.swift](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Networking/HTTPClient/NetworkError.swift)). purchases-android makes the same split with `isServerError` ([Backend.kt](https://github.com/RevenueCat/purchases-android/blob/main/purchases/src/main/kotlin/com/revenuecat/purchases/common/Backend.kt)).

## What every error looks like<a class="h-anchor" href="#what-every-error-looks-like" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-every-error-looks-like}
Every error has a JSON body with a numeric `code` and a `message`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -w</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">\n%{http_code}\n</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)"> http://localhost:8787/v1/receipts</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">TEST_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_user_id":"user_1","fetch_token":"not-a-token","product_id":"pro_monthly"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>{"code":7103,"message":"The receipt is not a valid Test Store purchase token."}</span></span>&#10;<span class="line"><span>400</span></span></code></pre></div>

## The codes, and where each one comes from<a class="h-anchor" href="#the-codes-and-where-each-one-comes-from" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-codes-and-where-each-one-comes-from}
The codes are defined in [`apps/server/src/errors.ts`](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/errors.ts). They are the numbers the RevenueCat SDKs already understand.

### Permanent: 4xx, the SDK finishes the transaction<a class="h-anchor" href="#permanent-4xx-the-sdk-finishes-the-transaction" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#permanent-4xx-the-sdk-finishes-the-transaction}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>HTTP</th>
<th>Code</th>
<th>Meaning</th>
<th>Thrown in</th>
<th>When</th>
</tr>
</thead>
<tbody>
<tr>
<td>401</td>
<td>7225</td>
<td>Invalid API key</td>
<td><code>routes/sdk.ts</code></td>
<td>The <code>Authorization: Bearer</code> key is missing or unknown. Every SDK call answers this, not only receipts</td>
</tr>
<tr>
<td>400</td>
<td>7220</td>
<td>Invalid app user ID</td>
<td><code>routes/sdk.ts</code></td>
<td><code>app_user_id</code> is empty or longer than 100 characters</td>
</tr>
<tr>
<td>400</td>
<td>7000</td>
<td>Bad request</td>
<td><code>routes/sdk.ts</code></td>
<td>A receipt posted with a secret key (<code>sk_</code>) has no <code>X-Platform</code> header, so FullRevenue cannot tell which app it is for</td>
</tr>
<tr>
<td>400</td>
<td>7662</td>
<td>Receipts for this store are not supported yet</td>
<td><code>routes/sdk.ts</code></td>
<td>The key belongs to a Web Billing app, or a non-Amazon key asked for Amazon receipt details</td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt</td>
<td><code>stores/amazon/index.ts</code></td>
<td>Amazon does not know the receipt or the Amazon user (<code>store_user_id</code> missing or wrong)</td>
</tr>
<tr>
<td>500</td>
<td>7101</td>
<td>Store problem</td>
<td><code>stores/amazon/api.ts</code></td>
<td>No Amazon shared key saved, or Amazon rejected it (RVS 496). The SDK keeps the purchase</td>
</tr>
<tr>
<td>503</td>
<td>7101</td>
<td>Store problem</td>
<td><code>stores/amazon/api.ts</code></td>
<td>Amazon's Receipt Verification Service is down, throttling or slow</td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt</td>
<td><code>stores/stripe/index.ts</code></td>
<td>Not a <code>sub_</code> or <code>cs_</code> id, unknown to Stripe, an expired Checkout Session, or a subscription whose first payment never completed</td>
</tr>
<tr>
<td>500</td>
<td>7101</td>
<td>Store problem</td>
<td><code>stores/stripe/api.ts</code></td>
<td>No Stripe key saved, or Stripe rejected it (401 or 403)</td>
</tr>
<tr>
<td>503</td>
<td>7101</td>
<td>Store problem</td>
<td><code>stores/stripe/index.ts</code></td>
<td>Stripe is unavailable, or the first invoice or Checkout Session is not paid yet: post again later</td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt</td>
<td><code>routes/sdk.ts</code></td>
<td>The body has neither <code>fetch_token</code> nor <code>app_transaction</code></td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt</td>
<td><code>stores/test-store.ts</code></td>
<td>The Test Store token is not <code>test_&lt;ms&gt;_&lt;id&gt;</code>, or <code>product_id</code> is missing</td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt</td>
<td><code>stores/apple/index.ts</code></td>
<td>The StoreKit 2 transaction's signature does not verify, the bundle ID does not match the app, the app receipt cannot be parsed, or it is an Xcode receipt without the <code>xcode_certificate</code> credential</td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt</td>
<td><code>stores/google/index.ts</code>, <code>stores/google/api.ts</code></td>
<td>The purchase token is missing or Google says it is not valid, <code>product_ids</code> is missing for a one-time product, or a pending purchase was cancelled</td>
</tr>
<tr>
<td>400</td>
<td>7102</td>
<td>Receipt already in use</td>
<td><code>services/purchases.ts</code></td>
<td>Another known user owns this purchase and the project's transfer behaviour is <code>keep</code>, or <code>transfer_if_no_active</code> while that user still has an active subscription</td>
</tr>
</tbody>
</table></div>

### Temporary: 5xx, the SDK retries<a class="h-anchor" href="#temporary-5xx-the-sdk-retries" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#temporary-5xx-the-sdk-retries}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>HTTP</th>
<th>Code</th>
<th>Meaning</th>
<th>Thrown in</th>
<th>When</th>
</tr>
</thead>
<tbody>
<tr>
<td>500</td>
<td>7234</td>
<td>App Store in-app purchase key problem</td>
<td><code>stores/apple/index.ts</code></td>
<td>A StoreKit 1 receipt arrived and the app has no in-app purchase key. The SDK retries after you add the key</td>
</tr>
<tr>
<td>500</td>
<td>7234</td>
<td>App Store in-app purchase key problem</td>
<td><code>stores/apple/api.ts</code></td>
<td>The key is incomplete, the private key is not a valid <code>.p8</code>, or Apple rejected it with 401</td>
</tr>
<tr>
<td>503</td>
<td>7101</td>
<td>Store problem</td>
<td><code>stores/apple/api.ts</code>, <code>stores/apple/index.ts</code></td>
<td>Apple could not be reached, answered 429 or 5xx, or returned something FullRevenue could not verify</td>
</tr>
<tr>
<td>503</td>
<td>7101</td>
<td>Store problem</td>
<td><code>stores/google/index.ts</code>, <code>stores/google/api.ts</code></td>
<td>The Google purchase is still pending payment, the service account is missing or rejected, the package name is wrong, or Google failed</td>
</tr>
<tr>
<td>500</td>
<td>7110</td>
<td>Internal error</td>
<td><code>errors.ts</code></td>
<td>Anything unexpected inside FullRevenue, such as a database error</td>
</tr>
</tbody>
</table></div>

A wrong App Store key or Google service account is your setup problem, not the customer's. That is why it answers 5xx: the purchase stays on the device until you fix the credentials.

## What to do<a class="h-anchor" href="#what-to-do" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-to-do}
1. **Read the `message`.** It names the cause, for example the bundle ID it expected.
2. **For 7225,** check that the SDK uses the public key of an app in this project. See [Which key goes where](/docs/concepts/projects-and-apps#which-key-goes-where).
3. **For 7103 from the App Store,** check the app's `bundle_id` matches the build you are testing. For Xcode StoreKit testing, add the `xcode_certificate` credential. See [How do I test purchases without real money?](/docs/help/test-sandbox-purchases)
4. **For 7103 from Google,** check the app's `package_name`, and that the purchase was made by this app.
5. **For 7102,** decide who should own restored purchases and set `transfer_behavior`. See [How do I restore purchases?](/docs/help/restore-purchases)
6. **For 7662,** use an App Store, Mac App Store, Google Play, Amazon Appstore, Stripe, Paddle, Roku, Galaxy Store or Test Store app. Web Billing is not supported yet.
7. **For 7234,** add the App Store in-app purchase key to the app. See [Connect the App Store](/docs/guides/app-store). For local development only, you can set `allow_unsigned_receipts`.
8. **For 7101 from Google,** run **Verify credentials** on the app page, or `POST /v2/projects/{project_id}/apps/{app_id}/actions/verify_credentials`, and grant the service account access in Play Console. See [Connect Google Play](/docs/guides/google-play).
9. **For 7110,** read the server log. The error is printed there with its stack. Open an issue if it looks like a bug.

After you fix a 5xx cause, you do not need to change the app. The transaction is still unfinished on the device, so the SDK posts it again the next time it retries pending transactions.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Why is my entitlement not active?](/docs/help/entitlement-not-active)
- [Troubleshooting by symptom](/docs/help/troubleshooting)
- [API errors](/docs/api/errors)
- [SDK endpoints](/docs/api/sdk-endpoints)
