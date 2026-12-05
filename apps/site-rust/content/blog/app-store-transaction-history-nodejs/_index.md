+++
title = "How to get App Store transaction history in Node.js | FullRevenue Blog"
description = "Fetch a customer's App Store purchases from your server with Apple's Node.js library: the API key, the V2 endpoint, paging, filters, rate limits and common errors."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "app-store-transaction-history-nodejs"
path = "/blog/app-store-transaction-history-nodejs"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How to get App Store transaction history in Node.js {#how-to-get-app-store-transaction-history-in-nodejs}

To get a customer's App Store purchases on your server, call Apple's Get Transaction History endpoint with any one of that customer's transaction IDs. In Node.js, the simplest way is Apple's own `@apple/app-store-server-library`: create an `AppStoreServerAPIClient` with an In-App Purchase key, call `getTransactionHistory` with `GetTransactionHistoryVersion.V2`, and page through the results until `hasMore` is false. The endpoint returns every product type, including finished consumables, and every state, including refunded and revoked purchases ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history)).

This post covers when you need the history, how to create the key, a complete Node.js example you can run, the filters and paging rules, rate limits, the errors you will meet, and how to keep the data current. Every fact about Apple links its source and was checked on November 9, 2026.

![Two columns: the steps to call Get Transaction History from Node.js, from one transaction ID to verified transactions, and the rules that trip people up, such as passing V2 and paging up to 20 at a time](/blog/assets/app-store-transaction-history-nodejs/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Endpoint:** `GET https://api.storekit.apple.com/inApps/v2/history/{transactionId}`, or `api.storekit-sandbox.apple.com` for sandbox. Any transaction ID that belongs to the customer works ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history)).
- **Use V2, not V1.** Apple deprecated V1, which skips finished consumables ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history-v1)). In version 3.1.0 of Apple's Node.js library, `getTransactionHistory` still defaults to V1, so pass `GetTransactionHistoryVersion.V2` yourself.
- **Paging:** each response holds up to 20 transactions, a `revision` token and `hasMore`. Send the same filters with every follow-up request.
- **Rate limit:** 50 requests per second per app in production, enforced over each hour. A `429` response carries a `Retry-After` header ([Apple](https://developer.apple.com/documentation/appstoreserverapi/identifying-rate-limits)).
- **Verify every item.** Each transaction is a signed JWS. Decode it with `SignedDataVerifier` and Apple's root certificate before you trust it.

## When you need the history on your server<a class="h-anchor" href="#when-you-need-the-history-on-your-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-you-need-the-history-on-your-server}

StoreKit 2 already gives the app the customer's current entitlements. The server needs its own copy for jobs the device cannot do:

1. **Restoring purchases on a new account or device.** The app sends one transaction ID, and the server finds everything that customer bought.
2. **Answering support tickets.** A customer says they paid, and you want to see every purchase, refund and upgrade in order. Our post on [looking up a purchase by order ID](/blog/look-up-purchase-by-order-id) covers the case where the customer only has a receipt email.
3. **Backfilling a new backend.** When you move from one system to another, the history rebuilds what each customer owns from Apple's own records.
4. **Reconciling.** A nightly job can compare what Apple says with what your database says, and fix any notification you missed.

If you only need to know whether a subscription is active right now, call Get All Subscription Statuses instead. It returns the latest transaction and renewal info for each subscription group in one request ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-all-subscription-statuses)).

## Step 1: Create an In-App Purchase key<a class="h-anchor" href="#step-1-create-an-in-app-purchase-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-create-an-in-app-purchase-key}

The App Store Server API accepts only requests signed with a JSON Web Token made from a private key you download from App Store Connect ([Apple](https://developer.apple.com/documentation/appstoreserverapi/creating-api-keys-to-authorize-api-requests)).

1. In App Store Connect, open **Users and Access** and then the **Integrations** tab.
2. Under **Keys** in the sidebar, choose **In-App Purchase**.
3. Click **Generate In-App Purchase Key**, give it a name and download the `.p8` file. Keep the file safe: Apple offers the private key for download only once and does not keep a copy ([Apple](https://developer.apple.com/documentation/appstoreserverapi/creating-api-keys-to-authorize-api-requests)).
4. Write down the **Key ID** and the **Issuer ID** shown on the same page.

Apple says to keep the key out of code repositories and client code, and to revoke it at once if you think it leaked. Store it in your secret manager and load it at runtime.

You also need Apple's root certificate to verify the signed transactions. Download **Apple Root CA - G3** from [Apple's certificate authority page](https://www.apple.com/certificateauthority/) and keep it next to your server code. It is public, so it can live in the repository.

## Step 2: Install the library<a class="h-anchor" href="#step-2-install-the-library" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-install-the-library}

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">npm</span><span style="color:var(--code-string)"> install</span><span style="color:var(--code-string)"> @apple/app-store-server-library</span></span></code></pre></div>

The library's README asks for Node 22 or later ([Apple on GitHub](https://github.com/apple/app-store-server-library-node)). It handles the JWT, the HTTP calls, the paging parameters and the JWS verification, so you write very little code.

## Step 3: Fetch and verify the full history<a class="h-anchor" href="#step-3-fetch-and-verify-the-full-history" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-fetch-and-verify-the-full-history}

This module fetches every page, verifies each transaction and returns plain objects. We ran it against Apple's sandbox with version 3.1.0 of the library.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JavaScript</span><button type="button" class="copy" aria-label="Copy JavaScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="js"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// history.mjs</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> readFileSync </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">node:fs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  AppStoreServerAPIClient</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> APIException</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> GetTransactionHistoryVersion</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  Order</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> ProductType</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> SignedDataVerifier</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">@apple/app-store-server-library</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> bundleId </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">com.example.app</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> appAppleId </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-constant)"> 1234567890</span><span style="color:var(--code-punct)">;</span><span style="color:var(--code-comment);font-style:italic"> // your app's Apple ID, required for production verification</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">function</span><span style="color:var(--code-function)"> clientFor</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">environment</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-keyword)"> new</span><span style="color:var(--code-function)"> AppStoreServerAPIClient</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">env</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">APPLE_IAP_KEY</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-comment);font-style:italic">   // contents of the .p8 file</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">env</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">APPLE_KEY_ID</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">env</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">APPLE_ISSUER_ID</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    bundleId</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    environment</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  );</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> roots </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-function)">readFileSync</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">AppleRootCA-G3.cer</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)];</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-function)"> verifierFor</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">environment</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> =></span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  new</span><span style="color:var(--code-function)"> SignedDataVerifier</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">roots</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> environment</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> bundleId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> environment </span><span style="color:var(--code-punct)">===</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">PRODUCTION </span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)"> appAppleId </span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> undefined</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> getHistory</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transactionId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> environment </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">PRODUCTION</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> client </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> clientFor</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">environment</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> verifier </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> verifierFor</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">environment</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> request </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> sort</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Order</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">ASCENDING </span><span style="color:var(--code-punct)">};</span><span style="color:var(--code-comment);font-style:italic"> // add filters here, and keep them for every page</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> transactions </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> [];</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  let</span><span style="color:var(--code-fg)"> revision </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  let</span><span style="color:var(--code-fg)"> page</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  do</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    page </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> client</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">getTransactionHistory</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transactionId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> revision</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> request</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> GetTransactionHistoryVersion</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">V2</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    for</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> signed </span><span style="color:var(--code-punct)">of</span><span style="color:var(--code-fg)"> page</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">signedTransactions</span><span style="color:var(--code-punct)"> ??</span><span style="color:var(--code-punct)"> [])</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">      transactions</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">push</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">await</span><span style="color:var(--code-fg)"> verifier</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">verifyAndDecodeTransaction</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">signed</span><span style="color:var(--code-punct)">));</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    revision </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> page</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">revision</span><span style="color:var(--code-punct)"> ??</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span><span style="color:var(--code-keyword)"> while</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">page</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">hasMore</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-fg)"> transactions</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Try production first; Apple answers 4040010 (transaction not found) from the wrong environment.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> getHistoryAnyEnvironment</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transactionId</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  try</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-function)"> getHistory</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transactionId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">PRODUCTION</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">e</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">e </span><span style="color:var(--code-punct)">instanceof</span><span style="color:var(--code-type)"> APIException</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-fg)"> e</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">apiError</span><span style="color:var(--code-punct)"> ===</span><span style="color:var(--code-constant)"> 4040010</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-function)"> getHistory</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transactionId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> Environment</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">SANDBOX</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    throw</span><span style="color:var(--code-fg)"> e</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Each decoded transaction has the fields you need to rebuild what a customer owns: `transactionId`, `originalTransactionId`, `productId`, `type`, `purchaseDate`, `expiresDate`, `revocationDate`, `price`, `currency`, `appAccountToken` and `environment`. A subscription's renewals share one `originalTransactionId`, so group by it to see each subscription as a single chain.

Where does the first transaction ID come from? A StoreKit 2 app reads `transaction.id` after a purchase and sends it to your server. An older StoreKit 1 app can send its app receipt instead, and the library's `ReceiptUtility.extractTransactionIdFromAppReceipt` pulls a transaction ID out of it without calling Apple.

## Step 4: Filter what you ask for<a class="h-anchor" href="#step-4-filter-what-you-ask-for" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-4-filter-what-you-ask-for}

The request accepts filters, and Apple returns only the transactions that match all of them ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Library field</th>
<th>Query parameter</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>startDate</code>, <code>endDate</code></td>
<td><code>startDate</code>, <code>endDate</code></td>
<td>Limits by purchase date, in milliseconds since 1970</td>
</tr>
<tr>
<td><code>productIds</code></td>
<td><code>productId</code></td>
<td>One or more product IDs</td>
</tr>
<tr>
<td><code>productTypes</code></td>
<td><code>productType</code></td>
<td><code>AUTO_RENEWABLE</code>, <code>NON_RENEWABLE</code>, <code>CONSUMABLE</code> or <code>NON_CONSUMABLE</code></td>
</tr>
<tr>
<td><code>subscriptionGroupIdentifiers</code></td>
<td><code>subscriptionGroupIdentifier</code></td>
<td>One or more subscription groups</td>
</tr>
<tr>
<td><code>inAppOwnershipType</code></td>
<td><code>inAppOwnershipType</code></td>
<td><code>PURCHASED</code> or <code>FAMILY_SHARED</code></td>
</tr>
<tr>
<td><code>revoked</code></td>
<td><code>revoked</code></td>
<td><code>true</code> for only revoked transactions, <code>false</code> to leave them out</td>
</tr>
<tr>
<td><code>sort</code></td>
<td><code>sort</code></td>
<td><code>ASCENDING</code> (the default, oldest first) or <code>DESCENDING</code></td>
</tr>
</tbody>
</table></div>

Two rules trip people up. First, the filters on every follow-up request must match the first request, or the `revision` token will not line up. Second, Apple sorts by the date a transaction was last modified, not by purchase date. An upgrade or a refund changes that date, so with `ASCENDING` you may see the same transaction twice, the second time with newer data. Store transactions by `transactionId` and let the later copy replace the earlier one.

For a support tool, `sort: Order.DESCENDING` with no other filter shows the newest activity first and is often all you need from the first page.

## Step 5: Respect the rate limit<a class="h-anchor" href="#step-5-respect-the-rate-limit" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-5-respect-the-rate-limit}

Apple allows 50 requests per second per app for this endpoint in production and enforces the limit over each hour ([Apple](https://developer.apple.com/documentation/appstoreserverapi/identifying-rate-limits)). A customer with 200 transactions needs 10 requests, so a backfill of 100,000 customers needs at least 100,000 requests, which takes more than half an hour even at the full rate.

For one-off lookups this never matters. For a backfill, run a small fixed number of requests at a time, space them out, and handle `429`. Apple's `RateLimitExceededError` comes with a `Retry-After` header that tells you when to try again, and Apple suggests logging the failure and queuing the job for later. Do not retry in a tight loop, because every retry counts against the same hourly limit.

## Errors you will meet<a class="h-anchor" href="#errors-you-will-meet" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#errors-you-will-meet}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Error</th>
<th>What it means</th>
<th>What to do</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>401</code></td>
<td>The JWT is wrong: bad key, Key ID, Issuer ID or bundle ID</td>
<td>Check the four values. Our example returns 401 when we run it with a made-up key</td>
</tr>
<tr>
<td><code>4040010</code></td>
<td>Transaction ID not found (<a href="https://developer.apple.com/documentation/appstoreserverapi/transactionidnotfounderror">Apple</a>)</td>
<td>Usually the wrong environment. Try sandbox, as the example does</td>
</tr>
<tr>
<td><code>429</code></td>
<td>Rate limit exceeded</td>
<td>Wait for <code>Retry-After</code>, then resume from the last <code>revision</code></td>
</tr>
<tr>
<td><code>5xx</code></td>
<td>A problem on Apple's side</td>
<td>Retry later. Never treat it as "the customer owns nothing"</td>
</tr>
</tbody>
</table></div>

The last row matters most. If your server turns an Apple outage into "no purchases", a paying customer loses access. Treat any error as "unknown" and keep what you already had.

## Keep the data current<a class="h-anchor" href="#keep-the-data-current" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#keep-the-data-current}

The history tells you the past at the moment you ask. To stay current, add App Store Server Notifications V2. Apple sends a notification for each renewal, refund, expiry and billing problem, and your server updates the same records the history created. Our guide to [App Store Server Notifications V2](/blog/app-store-server-notifications-v2) covers the setup, and our post on [server-side receipt validation](/blog/server-side-receipt-validation) covers the other App Store Server API calls. On the device, keep a [Transaction.updates listener](/blog/storekit-2-transaction-updates) running from launch.

A good pattern is to call the history once when you first see a customer, then rely on notifications, and run a nightly job that calls the history again for any customer whose records look wrong.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

FullRevenue is an open-source backend for in-app purchases that works with the RevenueCat SDK. It does this work for you on every purchase, and you can read the code.

- **It asks Apple for the full history.** When the SDK posts a purchase, the server calls `GET /inApps/v2/history/{transactionId}` with the app's In-App Purchase key, follows every page, and verifies each transaction ([source](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/apple/api.ts)). It tries production first and falls back to sandbox when Apple does not know the transaction ([source](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/stores/apple/index.ts)).
- **It keeps the data current.** FullRevenue processes App Store Server Notifications V2 and updates the same customer. The [App Store guide](/docs/guides/app-store) shows where to paste the key and the notification URL.
- **It gives the history back to you.** The REST API lists each subscription's transactions (`GET /v2/projects/{project_id}/subscriptions/{subscription_id}/transactions`, see the [REST reference](/docs/api/rest-v2)), and the [full export](/docs/guides/move-projects) includes every transaction, so you do not need to call Apple yourself.

To be clear about where this stands: a real App Store sandbox purchase has run end to end against FullRevenue Cloud on a physical iPhone, and FullRevenue processes the live production notifications of one real app. It does not yet have years of production traffic.

New apps install the [FullRevenue SDK](/docs/sdks). Its code says `import RevenueCat` because it is built from RevenueCat's MIT-licensed SDK, and it needs no RevenueCat account. The [quickstart](/docs/getting-started/quickstart) gets a first test purchase working in a few minutes.

**Switching from RevenueCat? Keep your SDK and change one line.** An app that ships the RevenueCat SDK can point its proxy URL at FullRevenue and keep its code, offerings and customers. See the [migration guide](https://up.vocostar.com/migrate-from-revenuecat), the [comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and the [RevenueCat fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month. See [pricing](https://up.vocostar.com/pricing).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is the App Store Get Transaction History endpoint?<a class="h-anchor" href="#what-is-the-app-store-get-transaction-history-endpoint" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-app-store-get-transaction-history-endpoint}

It is an App Store Server API call that returns a customer's in-app purchase transactions for your app, starting from any one of their transaction IDs. The V2 endpoint returns every product type, including finished consumables, in every state ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history)).

### Should I use Get Transaction History V1 or V2?<a class="h-anchor" href="#should-i-use-get-transaction-history-v1-or-v2" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-use-get-transaction-history-v1-or-v2}

Use V2. Apple deprecated V1, which leaves out finished consumable purchases ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history-v1)). In Apple's Node.js library, pass `GetTransactionHistoryVersion.V2`, because the method still defaults to V1.

### How many transactions does each page return?<a class="h-anchor" href="#how-many-transactions-does-each-page-return" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-many-transactions-does-each-page-return}

Up to 20. Each response includes a `revision` token and `hasMore`. Send the token with the same filters to get the next page, and stop when `hasMore` is false ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history)).

### Why does Apple say the transaction ID was not found?<a class="h-anchor" href="#why-does-apple-say-the-transaction-id-was-not-found" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-does-apple-say-the-transaction-id-was-not-found}

Error `4040010` usually means you called the wrong environment, such as production for a sandbox purchase. Call the other environment, or read the `environment` field of the transaction the app sent you ([Apple](https://developer.apple.com/documentation/appstoreserverapi/transactionidnotfounderror)).

### Does the transaction history include refunds?<a class="h-anchor" href="#does-the-transaction-history-include-refunds" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-the-transaction-history-include-refunds}

Yes. The endpoint returns refunded and revoked transactions, with a `revocationDate` and a reason. Set `revoked` to `false` to leave them out, or to `true` to get only them ([Apple](https://developer.apple.com/documentation/appstoreserverapi/get-transaction-history)).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
