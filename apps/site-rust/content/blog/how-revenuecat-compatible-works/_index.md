+++
title = "How FullRevenue stays compatible with the RevenueCat SDK | FullRevenue"
description = "The endpoints the SDK calls, the customer info it decodes, the 4xx/5xx rule that protects purchases, the contract tests, and response signing byte by byte."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "how-revenuecat-compatible-works"
path = "/blog/how-revenuecat-compatible-works"
active_nav = "/blog"
og_type = "article"
image = "og/blog/how-revenuecat-compatible-works.png"
image_width = 1200
image_height = 630
image_alt = "How FullRevenue stays compatible with the RevenueCat SDK | FullRevenue"
modified = "2026-11-23"
+++


# How FullRevenue stays compatible with the RevenueCat SDK {#how-fullrevenue-stays-compatible-with-the-revenuecat-sdk}

FullRevenue works with the RevenueCat SDK because it answers the SDK's HTTP calls with the same paths, the same JSON, the same headers and the same error codes the SDK expects. We do not guess that shape: the tests run the request and response samples from the SDKs' own test suites against our server, and a change that breaks one does not merge. This post walks through the contract, from the endpoints to the signature bytes, and ends with what proxy mode cannot fix.

## The SDK talks to a handful of endpoints<a class="h-anchor" href="#the-sdk-talks-to-a-handful-of-endpoints" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-sdk-talks-to-a-handful-of-endpoints}
Every RevenueCat SDK accepts a proxy URL and sends its API calls there instead of RevenueCat's host. FullRevenue serves those calls. The ones that matter most:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Endpoint</th>
<th>What the SDK uses it for</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>GET /v1/subscribers/{app_user_id}</code></td>
<td>Customer info: active entitlements, subscriptions, one-time purchases</td>
</tr>
<tr>
<td><code>GET /v1/subscribers/{app_user_id}/offerings</code></td>
<td>The offerings and packages the paywall shows</td>
</tr>
<tr>
<td><code>POST /v1/receipts</code></td>
<td>Every purchase, restore and sync</td>
</tr>
<tr>
<td><code>POST /v1/subscribers/identify</code></td>
<td><code>logIn</code>: 201 when the user is new, 200 when it existed</td>
</tr>
<tr>
<td><code>POST /v1/subscribers/{app_user_id}/attributes</code></td>
<td>Customer attributes such as <code>$email</code></td>
</tr>
<tr>
<td><code>GET /v1/product_entitlement_mapping</code></td>
<td>Offline entitlements when the server is unreachable</td>
</tr>
</tbody>
</table></div>

Every call carries `Authorization: Bearer <public app key>`. The key prefix, such as `appl_`, `goog_` or `test_`, is the same as RevenueCat's, so SDK checks on the prefix pass. FullRevenue also serves the smaller calls the SDK makes on start, such as remote configuration, events and diagnostics. When a feature is not built, the answer is shaped so the SDK hides it. Customer Center answers 404, virtual currencies answer an empty list, and remote configuration answers 204.

## Customer info is the heart of the contract<a class="h-anchor" href="#customer-info-is-the-heart-of-the-contract" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#customer-info-is-the-heart-of-the-contract}
The SDK decodes one JSON document into `CustomerInfo`. Here is a real one from a local server, after a Test Store purchase, shortened:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">request_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-09-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">request_date_ms</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1790800914034</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">subscriber</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">entitlements</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-property)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">expires_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-10-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">grace_period_expires_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">product_identifier</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">purchase_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-09-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">first_seen</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-09-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">management_url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">non_subscriptions</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {},</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">original_app_user_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">user_1</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    "</span><span style="color:var(--code-property)">subscriptions</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-property)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        "</span><span style="color:var(--code-property)">expires_date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">2026-10-30T20:41:54Z</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">is_sandbox</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">ownership_type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">PURCHASED</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">period_type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">normal</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        "</span><span style="color:var(--code-property)">store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">test_store</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">store_transaction_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">test_1790800914000_quickstart</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">unsubscribe_detected_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        "</span><span style="color:var(--code-property)">price</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">amount</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 9.99</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">currency</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">USD</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">purchased_products</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">pro_monthly</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">should_consume</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)"> }</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Two details show how exact this has to be. `purchased_products` tells Android whether to consume a one-time purchase: get it wrong and a consumable can be bought only once. And iOS matches a one-time purchase to its transaction through `store_transaction_id` inside `non_subscriptions`, so that field must be there.

## A 4xx finishes a purchase; a 5xx keeps it<a class="h-anchor" href="#a-4xx-finishes-a-purchase-a-5xx-keeps-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#a-4xx-finishes-a-purchase-a-5xx-keeps-it}
This is the rule we are strictest about. When `POST /v1/receipts` fails, the SDK looks at the status code. On a 4xx it treats the purchase as permanently bad and finishes the transaction. On a 5xx it keeps the transaction and retries later. You can see the rule in purchases-ios, where a failed post is "finishable" only when it is not a server error ([NetworkError.swift](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Networking/HTTPClient/NetworkError.swift)).

So a server that answers 4xx for its own bug can make a paying customer lose a purchase. FullRevenue never does. Its error handler turns anything unexpected into HTTP 500 with code 7110, and a store that is down or slow becomes 503 with code 7101. Only a receipt that can never be valid gets a 4xx:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>HTTP</th>
<th>Code</th>
<th>Meaning</th>
</tr>
</thead>
<tbody>
<tr>
<td>401</td>
<td>7225</td>
<td>Invalid API key</td>
</tr>
<tr>
<td>400</td>
<td>7103</td>
<td>Invalid receipt: bad signature, wrong bundle ID, malformed token</td>
</tr>
<tr>
<td>400</td>
<td>7102</td>
<td>Receipt already in use by another user, under the <code>keep</code> rule</td>
</tr>
<tr>
<td>400</td>
<td>7662</td>
<td>Receipts for this store are not supported yet</td>
</tr>
<tr>
<td>500</td>
<td>7234</td>
<td>App Store in-app purchase key missing or rejected, so the app retries after you fix it</td>
</tr>
<tr>
<td>503</td>
<td>7101</td>
<td>Apple or Google failed; try again</td>
</tr>
<tr>
<td>500</td>
<td>7110</td>
<td>Anything unexpected inside FullRevenue</td>
</tr>
</tbody>
</table></div>

A missing App Store key is a 5xx on purpose. It is your setup problem, not the customer's, so the purchase waits on the device until you add the key. Every code is listed, with where it is thrown, in [4xx or 5xx](/docs/help/receipt-errors-4xx-vs-5xx).

## The tests use the SDKs' own samples<a class="h-anchor" href="#the-tests-use-the-sdks-own-samples" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-tests-use-the-sdks-own-samples}
The RevenueCat SDKs are MIT-licensed, and their test suites contain real request and response samples. We copied 94 of them from purchases-ios and purchases-android into `packages/contract/fixtures`, with the upstream notice. The contract tests do three things with them:
1. Check that the real RevenueCat responses pass our schemas, so the schemas are right.
2. Run the same requests against FullRevenue and check that our responses pass the same schemas, with the same keys.
3. Cover the behaviour around them: 201 versus 200 on `logIn`, 7102 under the `keep` rule, `should_consume` for consumables, the `TRANSFER` event on a restore.

For the REST API, the tests validate our `/v2` responses against the response schemas in RevenueCat's published OpenAPI files ([API v2 reference](https://www.revenuecat.com/docs/api-v2)). The spec files are not copied into our repository, so this suite runs where the spec is downloaded.

Webhooks get their own test. For every event type we send, it builds the event through the real purchase pipeline and compares it, key by key, with a RevenueCat sample payload. The keys must be the same, `null` where the sample has `null`, and left out where the sample leaves them out. Three keys are on a short, documented list of gaps: `experiments`, `renewal_number` and `metadata`.

## Response signing, byte by byte<a class="h-anchor" href="#response-signing-byte-by-byte" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#response-signing-byte-by-byte}
Recent RevenueCat SDKs can verify that a response came from a server holding the right key. RevenueCat calls this Trusted Entitlements ([RevenueCat docs](https://www.revenuecat.com/docs/customers/trusted-entitlements)). FullRevenue implements the same wire format, read from the MIT source of purchases-ios ([Signing.swift](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Security/Signing.swift)) and purchases-android.

When `FULLREVENUE_SIGNING_KEY` holds an Ed25519 seed, the server adds an `X-Signature` header to every 2xx and 3xx response under `/v1` and `/rcbilling`. It is base64 of 180 bytes:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Bytes</th>
<th>Content</th>
</tr>
</thead>
<tbody>
<tr>
<td>0 to 31</td>
<td>An intermediate Ed25519 public key</td>
</tr>
<tr>
<td>32 to 35</td>
<td>The intermediate key's expiry, in days since 1970, little-endian</td>
</tr>
<tr>
<td>36 to 99</td>
<td>The root key's signature over the expiry and the intermediate key</td>
</tr>
<tr>
<td>100 to 115</td>
<td>A random salt</td>
</tr>
<tr>
<td>116 to 179</td>
<td>The intermediate key's signature over the message</td>
</tr>
</tbody>
</table></div>

The message is the salt, then the API key, the request's `X-Nonce`, the raw request path, `X-Post-Params-Hash`, `X-Headers-Hash`, `X-RevenueCat-Request-Time`, `X-RevenueCat-ETag`, and the response body. The server mints an intermediate key in memory, valid for 30 days, and replaces it when 7 days are left. The public root key is at `GET /.well-known/fullrevenue-signing-key`.

The test for this is simple. An independent verifier first accepts the eight real RevenueCat production signatures published in the purchases-ios test suite, which proves it reads the bytes the way the SDKs do. Then it accepts our signatures, and rejects a changed body, nonce, path, API key or request time, a wrong root key, and an expired intermediate key.

## What proxy mode cannot fix<a class="h-anchor" href="#what-proxy-mode-cannot-fix" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-proxy-mode-cannot-fix}
The proxy URL moves the API calls. It cannot change what is compiled into the SDK.
- **The signing key.** The stock SDK trusts RevenueCat's key, and we cannot sign with it. With verification on, every FullRevenue response reads as `FAILED`. Apps turn the check off.
- **Traffic that ignores the proxy.** The stock Android SDK sends diagnostics, paywall events and ad events to RevenueCat's hosts even behind a proxy. The stock purchases-js sends analytics events to RevenueCat unless you turn them off.
- **Platforms where the proxy does not work.** On Flutter web, the stock SDK ignores `setProxyURL`.

That is why we maintain MIT forks of all ten SDKs. They carry a different signing key and close these gaps, and they keep every name your code imports. The details are in [Why we forked the RevenueCat SDKs](/blog/why-we-forked-the-revenuecat-sdks).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
