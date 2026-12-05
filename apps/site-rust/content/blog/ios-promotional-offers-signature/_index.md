+++
title = "iOS promotional offers: how the signature works and how to sign"
description = "Promotional offers need a signature from your server. See the seven signed fields, a Node.js example, the StoreKit 2 call and how FullRevenue signs it."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "ios-promotional-offers-signature"
path = "/blog/ios-promotional-offers-signature"
active_nav = "/blog"
og_type = "article"
image = "og/blog/ios-promotional-offers-signature.png"
image_width = 1200
image_height = 630
image_alt = "iOS promotional offers: how the signature works and how to sign"
modified = "2026-11-23"
+++


# iOS promotional offers: how the signature works and how to sign {#ios-promotional-offers-how-the-signature-works-and-how-to-sign}

A promotional offer is a discount your app shows to someone who has subscribed before. Apple only accepts it if your server signs it with your In-App Purchase key. Your server joins seven values into one string, signs it with ECDSA and SHA-256, and returns the signature with a key ID, a nonce and a timestamp. The app attaches those to the purchase, and Apple checks them.

FullRevenue does the signing for you. When the RevenueCat SDK asks for an offer, FullRevenue signs it with the app's In-App Purchase key. This post shows what is inside the signature, so you can sign it yourself or debug a failure. Sources are Apple and RevenueCat docs, checked in October 2026.

![Sequence: the app asks your server for a signature, the server signs with the In-App Purchase key and replies, the app buys with the offer, and Apple verifies the signature](/blog/assets/ios-promotional-offers-signature/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Why a signature.** Your server holds a private key that never ships in the app. The signature proves the offer came from you ([Apple](https://developer.apple.com/documentation/storekit/setting-up-promotional-offers)).
- **What is signed.** App bundle ID, key ID, product ID, offer ID, app account token, nonce and timestamp, joined with the invisible character U+2063 ([Apple](https://developer.apple.com/documentation/storekit/generating-a-signature-for-promotional-offers)).
- **How.** Sign with your PKCS #8 private key using ECDSA with SHA-256. The result is DER-formatted. Encode it as Base64 (same source).
- **One use only.** Each payload, signature and nonce is valid for one buy request, even if that purchase fails (same source).
- **Who qualifies.** Apple treats anyone with an existing or expired subscription in the app as eligible. Your own rules narrow that down ([Apple](https://developer.apple.com/documentation/storekit/implementing-promotional-offers-in-your-app)).

## Which offer needs a signature?<a class="h-anchor" href="#which-offer-needs-a-signature" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-offer-needs-a-signature}

Only promotional offers do. RevenueCat's iOS offers guide lists the four types and which ones need your In-App Purchase key ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/ios-subscription-offers)). The "Signature" column below is our reading of how each type is purchased.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Offer type</th>
<th>Who gets it</th>
<th>Signature from your server</th>
</tr>
</thead>
<tbody>
<tr>
<td>Introductory offer</td>
<td>New subscribers, applied by Apple</td>
<td>No</td>
</tr>
<tr>
<td>Promotional offer</td>
<td>Existing and lapsed subscribers, chosen by your app</td>
<td>Yes</td>
</tr>
<tr>
<td>Offer code</td>
<td>New and existing subscribers who hold a code</td>
<td>No. See <a href="/blog/ios-subscription-offer-codes">offer codes</a></td>
</tr>
<tr>
<td>Win-back offer</td>
<td>Lapsed subscribers on iOS 18 and later</td>
<td>No. See <a href="https://up.vocostar.com/docs/guides/win-back-offers">FullRevenue's win-back guide</a></td>
</tr>
</tbody>
</table></div>

Apple lets you have up to 10 active promotional offers per subscription. The offer can be pay as you go, pay up front or free. You cannot limit it to some countries. After you create it, you can edit only the price ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-promotional-offers-for-auto-renewable-subscriptions)).

## Step 1: Generate the In-App Purchase key<a class="h-anchor" href="#step-1-generate-the-in-app-purchase-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-generate-the-in-app-purchase-key}

Create the key in App Store Connect under **Users and Access, Integrations, In-App Purchase**. Apple says the key does not expire and works for any app in your account. You can download the private half only once, so store it somewhere safe. Never put it in your app, a code repository or any client-side code ([Apple](https://developer.apple.com/documentation/storekit/setting-up-promotional-offers)).

## Step 2: Build and sign the string<a class="h-anchor" href="#step-2-build-and-sign-the-string" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-build-and-sign-the-string}

Combine these values in this order with the character `⁣` between them. Use lowercase for the nonce and the app account token ([Apple](https://developer.apple.com/documentation/storekit/generating-a-signature-for-promotional-offers)).

![The seven signed fields in order, separated by an invisible U+2063 character, then signed with ECDSA P-256 and SHA-256 and encoded as Base64](/blog/assets/ios-promotional-offers-signature/signed-fields.svg)

Here is a Node.js version of the steps. Node's `createSign` returns a DER-encoded ECDSA signature for an EC key, which is the format Apple wants.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JavaScript</span><button type="button" class="copy" aria-label="Copy JavaScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="js"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> createSign</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> randomUUID </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">node:crypto</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> readFileSync </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">node:fs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> KEY_ID </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">ABC123DEFG</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span><span style="color:var(--code-comment);font-style:italic"> // the In-App Purchase key's ID</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> PRIVATE_KEY </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> readFileSync</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">AuthKey_ABC123DEFG.p8</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">utf8</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> signOffer</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-fg)"> bundleId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> productId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> offerId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> appAccountToken </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> ""</span><span style="color:var(--code-punct)"> })</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> nonce </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> randomUUID</span><span style="color:var(--code-punct)">().</span><span style="color:var(--code-function)">toLowerCase</span><span style="color:var(--code-punct)">();</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> timestamp </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Date</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">now</span><span style="color:var(--code-punct)">();</span><span style="color:var(--code-comment);font-style:italic"> // UNIX time in milliseconds</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> payload </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> [</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    bundleId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> KEY_ID</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> productId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> offerId</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    appAccountToken</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">toLowerCase</span><span style="color:var(--code-punct)">(),</span><span style="color:var(--code-fg)"> nonce</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> timestamp</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  ].</span><span style="color:var(--code-function)">join</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">⁣</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  const</span><span style="color:var(--code-fg)"> signature </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> createSign</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">SHA256</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">).</span><span style="color:var(--code-function)">update</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">payload</span><span style="color:var(--code-punct)">).</span><span style="color:var(--code-function)">sign</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">PRIVATE_KEY</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">base64</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  return</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> keyIdentifier</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> KEY_ID</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> nonce</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> timestamp</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> signature </span><span style="color:var(--code-punct)">};</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Apple suggests checking your signatures with the public half of the key. You can make it with `openssl ec -in AuthKey_ABC123DEFG.p8 -pubout -out public_key.pem`.

## Step 3: Return the values and buy in the app<a class="h-anchor" href="#step-3-return-the-values-and-buy-in-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-return-the-values-and-buy-in-the-app}

Your endpoint answers with the signature, the nonce, the timestamp and the key ID, over HTTPS. Apple's advice is to sign when you display the offer, to keep the delay short ([Apple](https://developer.apple.com/documentation/storekit/implementing-promotional-offers-in-your-app)). In StoreKit 2, the app passes them as a purchase option:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> option </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Product.PurchaseOption.</span><span style="color:var(--code-function)">promotionalOffer</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    offerID</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">winback_half_price</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">,   </span><span style="color:var(--code-comment);font-style:italic">// the offer identifier from App Store Connect</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    keyID</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> keyIdentifier,</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    nonce</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> nonce,                    </span><span style="color:var(--code-comment);font-style:italic">// UUID</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    signature</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> signatureData,        </span><span style="color:var(--code-comment);font-style:italic">// the Base64 string decoded to Data</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    timestamp</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> timestamp             </span><span style="color:var(--code-comment);font-style:italic">// Int, milliseconds</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> product.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">options</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> [option]</span><span style="color:var(--code-punct)">)</span></span></code></pre></div>

The `nonce` must be lowercase. If you also set `appAccountToken(_:)` on the purchase, the same value must go into the signature ([Apple](https://developer.apple.com/documentation/storekit/product/purchaseoption/promotionaloffer%28offerid:keyid:nonce:signature:timestamp:%29)). If Apple finds that the signature does not match the payment, the transaction fails. StoreKit 2 also has a variant that takes a compact JWS signature, `promotionalOffer(_:compactJWS:)`. This post covers the classic signature.

## How does the RevenueCat SDK do this?<a class="h-anchor" href="#how-does-the-revenuecat-sdk-do-this" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-the-revenuecat-sdk-do-this}

With RevenueCat's SDK you write no signing code. You ask for the offer, and the SDK calls your backend. RevenueCat's guide shows the calls ([RevenueCat](https://www.revenuecat.com/docs/subscription-guidance/subscription-offers/ios-subscription-offers)):

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Use the Promotional Offer Product Code from App Store Connect.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">if</span><span style="color:var(--code-keyword)"> let</span><span style="color:var(--code-fg)"> discount </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> package</span><span style="color:var(--code-fg)">.storeProduct.discounts.</span><span style="color:var(--code-function)">first</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">where</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    $0</span><span style="color:var(--code-fg)">.offerIdentifier </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">winback_half_price</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">})</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> promoOffer </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">promotionalOffer</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        forProductDiscount</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> discount,</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        product</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-keyword)"> package</span><span style="color:var(--code-fg)">.storeProduct</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    )</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // Show the offer's terms, then buy:</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    Purchases.shared.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">package</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-keyword)"> package</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">promotionalOffer</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> promoOffer</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        transaction, customerInfo, error, userCancelled </span><span style="color:var(--code-keyword)">in</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Check customerInfo.entitlements as usual.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

RevenueCat's guide says to match on the offer's product code, not its reference name. It also says Apple enforces the existing-or-lapsed rule, so a customer who does not qualify sees the regular price.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

The SDK's call goes to `POST /v1/offers` on your FullRevenue server. FullRevenue signs the offer with the app's In-App Purchase key, the same key it uses to read subscription history from Apple, and returns the key ID, nonce, timestamp and signature in the SDK's response format. The steps:

1. Add the In-App Purchase key to the app in the dashboard ([App Store guide](https://up.vocostar.com/docs/guides/app-store)).
2. Create the promotional offer in App Store Connect.
3. Use the code above. Keep the proxy URL pointed at FullRevenue.

A trimmed version of the request the SDK sends looks like this. You never have to make it yourself.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> https://up.vocostar.com/v1/offers</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">APPL_PUBLIC_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">X-StoreKit-Version: 2</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"app_user_id":"user_1","generate_offers":[{"offer_id":"winback_half_price","product_id":"pro_monthly"}]}</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic"># {"offers":[{"key_id":"ABC123DEFG","offer_id":"winback_half_price","product_id":"pro_monthly",</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">#   "signature_data":{"nonce":"...","signature":"...","timestamp":1790800914034}}]}</span></span></code></pre></div>

Details that matter:

- **The app account token.** FullRevenue signs the app user ID as the token when it is a UUID, and an empty token otherwise. That matches what the SDK puts on the StoreKit 2 payment.
- **No key, no signature.** Without an In-App Purchase key, FullRevenue answers with error code 7234, and only that offer fails. A Test Store key gets the same answer.
- **Where it is used.** The Customer Center's cancellation and refund offers use the same signing ([retention guide](https://up.vocostar.com/docs/guides/retention)).
- **What it records.** A promotional redemption arrives as a period with `offer_type: promotional`, and `offer_code` holds the offer identifier.

Status today: the signature format is checked by contract tests that verify it with the key's public half, and no promotional offer has been redeemed on a real device against FullRevenue yet. Run one sandbox purchase before you ship ([sandbox testing](/blog/sandbox-testing-in-app-purchases)).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. See the [App Store store page](https://up.vocostar.com/stores/app-store), [win-back feature page](https://up.vocostar.com/features/win-back) and [iOS SDK guide](https://up.vocostar.com/sdks/ios).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Why does my promotional offer purchase fail?<a class="h-anchor" href="#why-does-my-promotional-offer-purchase-fail" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-does-my-promotional-offer-purchase-fail}

Apple fails the transaction when the signature does not match the payment. Check that the bundle ID, key ID, product ID and offer ID are exact, that the nonce and token are lowercase, that you did not reuse a nonce, and that the app account token you signed is the one you set on the purchase. After a failure you need a new signature ([Apple](https://developer.apple.com/documentation/storekit/implementing-promotional-offers-in-your-app)).

### Do I need a server to sign promotional offers?<a class="h-anchor" href="#do-i-need-a-server-to-sign-promotional-offers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-a-server-to-sign-promotional-offers}

Yes. The private key must never be in the app, so a server or a service such as FullRevenue has to sign each offer ([Apple](https://developer.apple.com/documentation/storekit/setting-up-promotional-offers)).

### How do I decide who is eligible?<a class="h-anchor" href="#how-do-i-decide-who-is-eligible" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-decide-who-is-eligible}

Apple covers the basic rule: the customer must have an existing or expired subscription. You add the rest. Apple suggests using the `DID_CHANGE_RENEWAL_STATUS` server notification, which fires when auto-renew changes, to find customers who may be about to leave ([Apple](https://developer.apple.com/documentation/storekit/implementing-promotional-offers-in-your-app)).

### How many promotional offers can one subscription have?<a class="h-anchor" href="#how-many-promotional-offers-can-one-subscription-have" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-many-promotional-offers-can-one-subscription-have}

Up to 10 active at once ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-promotional-offers-for-auto-renewable-subscriptions)).

### Is a promotional offer the same as a win-back offer?<a class="h-anchor" href="#is-a-promotional-offer-the-same-as-a-win-back-offer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-a-promotional-offer-the-same-as-a-win-back-offer}

No. A win-back offer is for lapsed subscribers on iOS 18 and later, Apple shows it in several places, and it needs no signature. A promotional offer is shown by your app and needs one ([FullRevenue](https://up.vocostar.com/docs/guides/win-back-offers)).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
