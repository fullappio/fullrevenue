+++
title = "How to sell credits in an AI app with in-app purchases | FullRevenue"
description = "Sell AI credits as consumable in-app purchases on iOS and Android: Apple's no-expiry rule, Google's 3-day consume rule, a server ledger, spending and refunds."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "sell-credits-in-app-purchases"
path = "/blog/sell-credits-in-app-purchases"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How to sell credits in an AI app with in-app purchases {#how-to-sell-credits-in-an-ai-app-with-in-app-purchases}

To sell credits in an AI app, create each credit pack as a **consumable** in-app purchase on the App Store and Google Play, and keep the balance on your own server, not on the device. The store charges the customer and gives you a transaction. Your server checks that transaction, adds the credits once, and subtracts credits each time the app makes an AI request. Apple requires that credits bought with in-app purchase never expire ([Apple](https://developer.apple.com/app-store/review/guidelines/)), and Google refunds a purchase that is not consumed or acknowledged within three days ([Google](https://developer.android.com/google/play/billing/integrate)).

This post explains the store rules, the ledger your server needs, the order of steps that avoids double credits and lost credits, how to handle refunds, and how FullRevenue does each step for you. Every fact about Apple, Google and RevenueCat links its source and was checked on November 2, 2026.

![A credit pack bought in the App Store or Google Play flows to the server, which adds credits to a ledger once per transaction and subtracts credits for each AI request](/blog/assets/sell-credits-in-app-purchases/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Use consumables for credit packs.** A pack of 100 or 500 credits is a consumable product on both stores. Customers can buy it again and again.
- **Credits may not expire.** Apple's guideline 3.1.1 says "any credits or in-game currencies purchased via in-app purchase may not expire" ([Apple](https://developer.apple.com/app-store/review/guidelines/)).
- **Consume on Android within three days.** Google refunds and revokes a purchase that is not acknowledged within three days; consuming it counts as acknowledging it ([Google](https://developer.android.com/google/play/billing/integrate)).
- **The device is not your record.** After a consumable is finished, StoreKit leaves it out of the transaction history by default ([Apple](https://developer.apple.com/documentation/storekit/transaction/all)). Keep the balance in a server ledger tied to the user's account.
- **Grant once per transaction ID, and spend on the server.** The store's transaction ID is the key that stops a retry from adding credits twice. The server, not the app, subtracts credits when it runs the AI request.

## Why AI apps sell credits<a class="h-anchor" href="#why-ai-apps-sell-credits" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-ai-apps-sell-credits}

An AI request has a real cost per call. A flat subscription works when usage is predictable, but a few heavy users can cost more than they pay. Credits tie the price to the work. Most apps pick one of three models:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Model</th>
<th>What the customer buys</th>
<th>Store product</th>
<th>Good for</th>
</tr>
</thead>
<tbody>
<tr>
<td>Credit packs</td>
<td>100, 500 or 2,000 credits, bought when needed</td>
<td>Consumable</td>
<td>Occasional use, such as image or video generation</td>
</tr>
<tr>
<td>Subscription with credits</td>
<td>A monthly plan that adds credits each renewal</td>
<td>Auto-renewable subscription</td>
<td>Regular use with a predictable bill</td>
</tr>
<tr>
<td>Both</td>
<td>A subscription, plus packs to top up</td>
<td>Subscription and consumables</td>
<td>Apps with a few heavy users</td>
</tr>
</tbody>
</table></div>

You can change models later. Start with the simplest one your usage fits, and keep the balance logic on the server so a change does not need an app update.

## What Apple and Google require<a class="h-anchor" href="#what-apple-and-google-require" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-apple-and-google-require}

**Apple.** Credits sold through in-app purchase must not expire, and you should offer a restore mechanism for restorable purchases ([Apple](https://developer.apple.com/app-store/review/guidelines/)). Consumables are not restorable in the store's sense, so "restore" for credits means the balance comes back when the customer signs in on a new device. That only works if the balance lives on your server.

StoreKit 2 also changes what the device can tell you. `Transaction.currentEntitlements` never includes consumables ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)). `Transaction.all` includes unfinished consumables and refunded ones, but leaves out finished consumables unless you set the `SKIncludeConsumableInAppPurchaseHistory` key in your Info.plist ([Apple](https://developer.apple.com/documentation/storekit/transaction/all)). Call `finish()` only after you have delivered the credits ([Apple](https://developer.apple.com/documentation/storekit/transaction/finish())), and treat your server as the place that remembers them.

**Google.** The purchase must be acknowledged within three days, or Google refunds it and revokes it ([Google](https://developer.android.com/google/play/billing/integrate)). For consumables, Google recommends consuming from your backend with `purchases.products.consume`, after checking `consumptionState`, and using `consumeAsync()` in the app only when there is no backend. Consuming both acknowledges the purchase and lets the customer buy the same pack again. Google also warns that consumption can fail, so your server must check that each purchase token has not been used before it grants anything ([Google](https://developer.android.com/google/play/billing/integrate)).

Since Google Play Billing Library 8, the device can no longer list consumed purchases, which makes a server record even more important. Our [Billing Library 8 post](/blog/google-play-billing-library-8-migration) explains that change.

## The ledger your server needs<a class="h-anchor" href="#the-ledger-your-server-needs" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-ledger-your-server-needs}

Store every change to a balance as one row, and compute the balance from the rows. A ledger is easy to audit, and it makes refunds and support questions simple to answer.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">SQL</span><button type="button" class="copy" aria-label="Copy SQL code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="sql"><code><span class="line"><span style="color:var(--code-keyword)">create</span><span style="color:var(--code-keyword)"> table</span><span style="color:var(--code-function)"> credit_ledger</span><span style="color:var(--code-fg)"> (</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  id          </span><span style="color:var(--code-keyword)">bigserial</span><span style="color:var(--code-keyword)"> primary key</span><span style="color:var(--code-fg)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  user_id     </span><span style="color:var(--code-keyword)">text</span><span style="color:var(--code-keyword)"> not null</span><span style="color:var(--code-fg)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  amount      </span><span style="color:var(--code-keyword)">integer</span><span style="color:var(--code-keyword)"> not null</span><span style="color:var(--code-fg)">,          </span><span style="color:var(--code-comment);font-style:italic">-- +100 for a pack, -3 for a request</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  source      </span><span style="color:var(--code-keyword)">text</span><span style="color:var(--code-keyword)"> not null</span><span style="color:var(--code-fg)">,             </span><span style="color:var(--code-comment);font-style:italic">-- 'purchase', 'spend', 'refund', 'support'</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  source_key  </span><span style="color:var(--code-keyword)">text</span><span style="color:var(--code-fg)">,                      </span><span style="color:var(--code-comment);font-style:italic">-- store transaction ID, or your request ID</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  created_at  </span><span style="color:var(--code-keyword)">timestamptz</span><span style="color:var(--code-keyword)"> not null</span><span style="color:var(--code-keyword)"> default</span><span style="color:var(--code-keyword)"> now</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-fg)">,</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  unique</span><span style="color:var(--code-fg)"> (source, source_key)            </span><span style="color:var(--code-comment);font-style:italic">-- the same purchase or request applies once</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">);</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">create</span><span style="color:var(--code-keyword)"> view</span><span style="color:var(--code-function)"> credit_balance</span><span style="color:var(--code-keyword)"> as</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  select</span><span style="color:var(--code-fg)"> user_id, </span><span style="color:var(--code-function)">sum</span><span style="color:var(--code-fg)">(amount) </span><span style="color:var(--code-keyword)">as</span><span style="color:var(--code-fg)"> balance </span><span style="color:var(--code-keyword)">from</span><span style="color:var(--code-fg)"> credit_ledger </span><span style="color:var(--code-keyword)">group by</span><span style="color:var(--code-fg)"> user_id;</span></span></code></pre></div>

The unique key is the important part. Apple can send the same notification more than once, the app can retry a request, and a customer can tap a button twice. Each of those inserts the same `source_key`, and the database ignores the copy.

Spending needs the same care. Subtract credits in the same transaction that checks the balance, so two requests at once cannot both spend the last credit:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JavaScript</span><button type="button" class="copy" aria-label="Copy JavaScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="js"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Node.js with pg. Spend `cost` credits for one AI request, once per requestId.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">export</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> function</span><span style="color:var(--code-function)"> spend</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">db</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> userId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> requestId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> cost</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">begin</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">  try</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">select pg_advisory_xact_lock(hashtext($1))</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-fg)">userId</span><span style="color:var(--code-punct)">]);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    const</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> rows </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-string)">select coalesce(sum(amount), 0) as balance from credit_ledger where user_id = $1</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-fg)">userId</span><span style="color:var(--code-punct)">]);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    if</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-function)">Number</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">rows</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-constant)">0</span><span style="color:var(--code-punct)">].</span><span style="color:var(--code-property)">balance</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> &#x3C;</span><span style="color:var(--code-fg)"> cost</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">rollback</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span><span style="color:var(--code-keyword)"> return</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> ok</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-property)"> reason</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">not_enough_credits</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> };</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-string)">insert into credit_ledger (user_id, amount, source, source_key) values ($1, $2, 'spend', $3) on conflict do nothing</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      [</span><span style="color:var(--code-fg)">userId</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> -</span><span style="color:var(--code-fg)">cost</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> requestId</span><span style="color:var(--code-punct)">]);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">commit</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    return</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-property)"> ok</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)"> };</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  }</span><span style="color:var(--code-keyword)"> catch</span><span style="color:var(--code-punct)"> (</span><span style="color:var(--code-fg)">e</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> db</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">query</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">rollback</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span><span style="color:var(--code-keyword)"> throw</span><span style="color:var(--code-fg)"> e</span><span style="color:var(--code-punct)">;</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

## The purchase flow, step by step<a class="h-anchor" href="#the-purchase-flow-step-by-step" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-purchase-flow-step-by-step}

1. **The customer taps a pack.** The app starts the purchase with StoreKit or Google Play Billing. On Android, pass your account ID as `obfuscatedAccountId` so the purchase carries it ([Google](https://developer.android.com/google/play/billing/integrate)). On iOS, pass a UUID for the account as the `appAccountToken` purchase option ([Apple](https://developer.apple.com/documentation/storekit/product/purchaseoption/appaccounttoken(_:))).
2. **The app sends the result to your server.** Send Apple's signed transaction, or Google's purchase token and product ID.
3. **The server verifies it with the store.** Check Apple's signature or call the App Store Server API, and call Google's Play Developer API for the token. Our [server-side validation post](/blog/server-side-receipt-validation) shows both.
4. **The server adds the credits.** Insert one ledger row with the transaction ID or purchase token as `source_key`.
5. **The server finishes the purchase.** Consume the Google purchase from the backend. Tell the app to call `finish()` on the Apple transaction.
6. **The app shows the new balance.** Read it from your server, not from a number the app keeps.

Do steps 3 and 4 before step 5. If you finish or consume first and your server then fails, the customer has paid and has nothing, and the store will not send the purchase to the app again.

Also listen to the stores directly. Purchases can complete when the app is closed, for example after a slow payment method on Android or an interrupted purchase on iOS. App Store Server Notifications and Google's real-time developer notifications let your server grant those too.

## Refunds and disputes<a class="h-anchor" href="#refunds-and-disputes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#refunds-and-disputes}

Customers can ask Apple or Google for a refund after they spend the credits. Decide your rule before launch: remove the refunded credits, let the balance go negative, or block new purchases until the balance is positive.

- **Apple** sends a `REFUND` notification, and for consumables it may first send a `CONSUMPTION_REQUEST` that asks how much of the purchase the customer used. A prompt, honest answer helps Apple decide. Our post on [Apple refund requests](/blog/apple-refund-requests-consumption-info) covers the fields and the deadline.
- **Google** reports refunds and chargebacks through voided purchase notifications and the Voided Purchases API. Our post on [Google Play refunds](/blog/google-play-refunds-and-chargebacks) shows both signals in Node.js.

A ledger makes both easy, because you can see exactly how many of the refunded credits the customer spent.

## How FullRevenue handles credits<a class="h-anchor" href="#how-fullrevenue-handles-credits" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-fullrevenue-handles-credits}

FullRevenue is an open-source backend for in-app purchases that works with the RevenueCat SDK. It has in-app currencies built in, so you do not have to build the ledger above.

- **Product grants.** Create a currency, such as `CRD`, and say how many credits each product adds. FullRevenue adds them when it records the purchase, renewal or trial start, using the store transaction ID as the ledger's idempotency key, so a replayed notification never adds credits twice ([source](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/virtual-currencies.ts)).
- **Spend from your server.** Your backend calls `POST /v2/projects/{project_id}/customers/{customer_id}/virtual_currencies/transactions` with `{"adjustments": {"CRD": -3}}` and an `Idempotency-Key` header. Nothing is applied if a balance would go below zero ([API reference](/docs/api/rest-v2#credit-or-spend-in-app-currency)).
- **Read the balance in the app.** The SDK reads balances with the RevenueCat SDK's virtual currency calls, such as `Purchases.shared.virtualCurrencies()` on iOS (SDK 5.32.0 and later) ([RevenueCat](https://www.revenuecat.com/docs/offerings/virtual-currency)).
- **Android consumption is handled.** FullRevenue tells the Android SDK to consume consumables once it has recorded them, so customers can buy the pack again ([Products and entitlements](/docs/concepts/products-and-entitlements)).
- **Apple consumption requests use the ledger.** When Apple asks about a consumable that grants credits, FullRevenue reports how much of that purchase's grant was spent, oldest credits first ([source](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/refunds.ts)). It records the refund but does not remove credits by itself, so your refund rule stays yours.
- **Webhooks and setup.** Each purchase grant sends a `VIRTUAL_CURRENCY_TRANSACTION` webhook event, and you create currencies and their product grants under **Product catalog > Virtual currencies** in the dashboard.
- **Rewarded ads can add credits too.** An ad reward can grant a fixed amount of a currency per view ([Ads](/docs/guides/ads)).

New apps install the [FullRevenue SDK](/docs/sdks). Its code says `import RevenueCat` because it is built from RevenueCat's MIT-licensed SDK, and it needs no RevenueCat account. Start with the [quickstart](/docs/getting-started/quickstart), and test credit packs with the [Test Store](/docs/guides/test-store) before your store products are ready.

**Switching from RevenueCat? Keep your SDK and change one line.** An app that ships the RevenueCat SDK can point its proxy URL at FullRevenue and keep its code, offerings and customers. FullRevenue's importer does not copy virtual currency balances yet, so plan to load balances through the API ([what differs](/docs/migrate/what-differs#migration)). See the [migration guide](https://up.vocostar.com/migrate-from-revenuecat), the [comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and the [RevenueCat fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month. See [pricing](https://up.vocostar.com/pricing).

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Can in-app purchase credits expire?<a class="h-anchor" href="#can-in-app-purchase-credits-expire" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-in-app-purchase-credits-expire}

Not on the App Store. Apple's guideline 3.1.1 says credits or in-game currencies purchased via in-app purchase may not expire ([Apple](https://developer.apple.com/app-store/review/guidelines/)). Show the customer their balance, and keep it on your server so it survives a new device.

### Should AI credits be a consumable or a subscription?<a class="h-anchor" href="#should-ai-credits-be-a-consumable-or-a-subscription" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-ai-credits-be-a-consumable-or-a-subscription}

Sell packs as consumables, and use an auto-renewable subscription if you want to add credits every month. Many AI apps offer both: a subscription with a monthly allowance and packs to top up. The store product type follows what the customer buys, not how you count credits.

### What happens if I don't consume a Google Play purchase?<a class="h-anchor" href="#what-happens-if-i-dont-consume-a-google-play-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-if-i-dont-consume-a-google-play-purchase}

Google refunds and revokes any purchase that is not acknowledged within three days, and consuming a consumable counts as acknowledging it ([Google](https://developer.android.com/google/play/billing/integrate)). An unconsumed pack also cannot be bought again, because the customer still owns it.

### Can credits bought on iOS be used on Android?<a class="h-anchor" href="#can-credits-bought-on-ios-be-used-on-android" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-credits-bought-on-ios-be-used-on-android}

Yes, if the balance belongs to the user's account on your server rather than to the device. Both stores' purchases add to the same ledger row for that user. Sign the customer in before purchase so you know whose balance to credit.

### How do I stop customers from getting credits twice?<a class="h-anchor" href="#how-do-i-stop-customers-from-getting-credits-twice" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-stop-customers-from-getting-credits-twice}

Use the store's transaction ID, or Google's purchase token, as a unique key when you add credits, and spend with your own request ID as the key. Retries and duplicate notifications then insert the same key and change nothing.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
