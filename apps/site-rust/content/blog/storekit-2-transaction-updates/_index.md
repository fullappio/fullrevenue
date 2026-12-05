+++
title = "How to handle StoreKit 2 Transaction.updates | FullRevenue Blog"
description = "updates listener at launch, verify each transaction, grant access, then call finish(). Code, Ask to Buy, refunds and what to do when the app is closed."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "storekit-2-transaction-updates"
path = "/blog/storekit-2-transaction-updates"
active_nav = "/blog"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How to handle StoreKit 2 Transaction.<wbr>updates {#how-to-handle-storekit-2-transactionupdates}

`Transaction.updates` is the StoreKit 2 stream that tells your app about purchases it did not start itself: renewals, Ask to Buy approvals, offer code redemptions, purchases made in the App Store and purchases made on another device. Apple says to start listening in a `Task` as soon as the app launches, because unfinished transactions arrive on this stream once, right after launch, and an app that is not listening misses them. For each transaction, check that it is verified, grant access, and then call `finish()`. When the app is closed the stream is silent, so a server that receives App Store Server Notifications covers the rest.

This post shows a complete listener in Swift, explains each case it receives, lists the mistakes that cause missed or repeated purchases, and shows what changes when you use the RevenueCat SDK or FullRevenue. Every Apple fact links Apple's documentation and was checked on October 19, 2026.

![The four doors a transaction can come through in StoreKit 2: the purchase call, Transaction.updates, currentEntitlements and the server, with which one fires while the app is running and which one fires while it is closed](/blog/assets/storekit-2-transaction-updates/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Start the listener at launch.** Apple says to create a `Task` that iterates `Transaction.updates` "as soon as your app launches" ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).
- **It carries purchases from outside your purchase call.** Apple lists Ask to Buy, offer code redemptions, App Store purchases and purchases on another device ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).
- **A purchase on the same device does not arrive there.** Apple returns it through `Product.PurchaseResult.success` instead ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).
- **Unfinished transactions arrive once, at launch.** Use `Transaction.unfinished` to read them again at any time ([Apple](https://developer.apple.com/documentation/storekit/transaction/unfinished)).
- **Call `finish()` only after you deliver.** Apple says to finish a transaction after you deliver the content or turn on the service ([Apple](https://developer.apple.com/documentation/storekit/transaction/finish%28%29)).
- **The stream only runs while the app runs.** Renewals and refunds that happen while the app is closed reach your server through App Store Server Notifications.

## What does Transaction.updates deliver?<a class="h-anchor" href="#what-does-transactionupdates-deliver" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-transactionupdates-deliver}

Apple describes `Transaction.updates` as the sequence that emits a transaction when the system creates or updates one outside the app or on other devices ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)). In practice, these are the cases you will see:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Case</th>
<th>Where it comes from</th>
<th>What your app should do</th>
</tr>
</thead>
<tbody>
<tr>
<td>Ask to Buy approved</td>
<td>A parent approves a child's request later</td>
<td>Grant access, finish</td>
</tr>
<tr>
<td>Offer code redeemed</td>
<td>The customer redeems a code in the App Store</td>
<td>Grant access, finish</td>
</tr>
<tr>
<td>Purchase in the App Store</td>
<td>A promoted in-app purchase bought on the App Store page</td>
<td>Grant access, finish</td>
</tr>
<tr>
<td>Purchase on another device</td>
<td>The same Apple account buys on an iPad or Mac</td>
<td>Grant access, finish</td>
</tr>
<tr>
<td>Renewal</td>
<td>The subscription renews while the app is running</td>
<td>Extend access, finish</td>
</tr>
<tr>
<td>Refund or revocation</td>
<td>Apple refunds it, or Family Sharing access is removed</td>
<td>Remove access, finish</td>
</tr>
<tr>
<td>Unfinished from last session</td>
<td>The app crashed or closed before calling <code>finish()</code></td>
<td>Grant access, finish</td>
</tr>
</tbody>
</table></div>

A purchase that the customer makes inside your app on the same device is the one case that does not come through this stream. Apple returns it from your `purchase()` call as `.success` ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)). If the call returns `.pending`, for example because Ask to Buy needs a parent's approval, Apple says the resulting transaction arrives later in `Transaction.updates` ([Apple](https://developer.apple.com/documentation/storekit/product/purchaseresult/pending)). So your purchase code and your listener must share the same "grant access" function.

## A complete listener in Swift<a class="h-anchor" href="#a-complete-listener-in-swift" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#a-complete-listener-in-swift}

Here is a small store class that starts the listener when it is created, handles every transaction the same way, and refreshes entitlements after each one. Create it once, early, for example as a property of your `App` struct.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> StoreKit</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-punct)">@</span><span style="color:var(--code-keyword)">MainActor</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">final</span><span style="color:var(--code-keyword)"> class</span><span style="color:var(--code-type)"> Store</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-type)"> ObservableObject </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    @</span><span style="color:var(--code-keyword)">Published</span><span style="color:var(--code-keyword)"> private</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">set</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> ownedProductIDs </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-type)"> Set</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">>()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    private</span><span style="color:var(--code-keyword)"> var</span><span style="color:var(--code-fg)"> updates: Task</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">Void</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-constant)">Never</span><span style="color:var(--code-punct)">>?</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    init</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Start listening before anything else, so no transaction is missed.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        updates </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> Task</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">priority</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .background</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> [</span><span style="color:var(--code-keyword)">weak</span><span style="color:var(--code-keyword)"> self</span><span style="color:var(--code-fg)">] </span><span style="color:var(--code-keyword)">in</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Transaction.updates </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">                await</span><span style="color:var(--code-keyword)"> self</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">handle</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">result</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-function)">        Task</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-function)"> refreshEntitlements</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    deinit</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> updates</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">cancel</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    func</span><span style="color:var(--code-function)"> purchase</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">_</span><span style="color:var(--code-fg)"> product: Product</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-keyword)"> throws</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        switch</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> product.</span><span style="color:var(--code-function)">purchase</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">success</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> result</span><span style="color:var(--code-punct)">):</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            await</span><span style="color:var(--code-function)"> handle</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">result</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        case</span><span style="color:var(--code-fg)"> .pending</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            break</span><span style="color:var(--code-comment);font-style:italic"> // For example Ask to Buy. The result arrives in Transaction.updates.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        case</span><span style="color:var(--code-fg)"> .userCancelled</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            break</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        @</span><span style="color:var(--code-keyword)">unknown</span><span style="color:var(--code-keyword)"> default</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            break</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    private</span><span style="color:var(--code-keyword)"> func</span><span style="color:var(--code-function)"> handle</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">_</span><span style="color:var(--code-fg)"> result: VerificationResult</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-fg)">Transaction</span><span style="color:var(--code-punct)">>)</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        guard</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> transaction</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">else</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            return</span><span style="color:var(--code-comment);font-style:italic"> // Do not grant access for a transaction that failed verification.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">        // Send transaction.jwsRepresentation to your server here if you have one.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        await</span><span style="color:var(--code-function)"> refreshEntitlements</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        await</span><span style="color:var(--code-fg)"> transaction.</span><span style="color:var(--code-function)">finish</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    func</span><span style="color:var(--code-function)"> refreshEntitlements</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-keyword)"> async</span><span style="color:var(--code-punct)"> {</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        var</span><span style="color:var(--code-fg)"> owned </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-type)"> Set</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-type)">String</span><span style="color:var(--code-punct)">>()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">        for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Transaction.currentEntitlements </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">            if</span><span style="color:var(--code-keyword)"> case</span><span style="color:var(--code-fg)"> .</span><span style="color:var(--code-function)">verified</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> transaction</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> =</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">                owned.</span><span style="color:var(--code-function)">insert</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">transaction.productID</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">            }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        }</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        ownedProductIDs </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> owned</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Three choices in this code matter.

1. **The listener starts in `init()`.** If you start it from a view's `onAppear`, a transaction that arrives before the view appears is lost.
2. **Access comes from `currentEntitlements`, not from the transaction alone.** Apple's `currentEntitlements` returns the latest transaction for each non-consumable and each subscription that is active or in a billing grace period, and leaves out refunded and revoked products ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)). Recomputing from it after every update handles renewals, upgrades and refunds with one code path.
3. **`finish()` comes last.** Apple says to finish after you deliver the content or turn on the service ([Apple](https://developer.apple.com/documentation/storekit/transaction/finish%28%29)). If you send the transaction to a server, finish only after the server accepts it.

## How do refunds arrive?<a class="h-anchor" href="#how-do-refunds-arrive" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-refunds-arrive}

A refund or a Family Sharing revocation also comes through `Transaction.updates`. The transaction has a `revocationDate`, which Apple defines as the date the App Store refunded the transaction or revoked it from Family Sharing ([Apple](https://developer.apple.com/documentation/storekit/transaction/revocationdate)). The listener above handles it without a special case, because `currentEntitlements` no longer includes the product. If your app stores access anywhere else, check `revocationDate` and remove access there too.

Consumables are different. They never appear in `currentEntitlements`, so keep their balance yourself. Apple says unfinished consumables are available from `Transaction.unfinished` and `Transaction.all` ([Apple](https://developer.apple.com/documentation/storekit/transaction/currententitlements)), and `Transaction.all` includes finished consumables only when they are refunded or revoked, unless you set the `SKIncludeConsumableInAppPurchaseHistory` key to true ([Apple](https://developer.apple.com/documentation/storekit/transaction/all)).

## Five mistakes that cause missed or repeated purchases<a class="h-anchor" href="#five-mistakes-that-cause-missed-or-repeated-purchases" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#five-mistakes-that-cause-missed-or-repeated-purchases}

These are the problems developers report most often on Apple's developer forums about this stream, such as a listener that never fires in an [Ask to Buy test](https://developer.apple.com/forums/thread/695394) or a [listener that stops working](https://developer.apple.com/forums/thread/732096).

1. **Starting the listener late.** Unfinished transactions arrive once, right after launch ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)). Start the task in your app's entry point, not in a screen.
2. **Never calling `finish()`.** An unfinished transaction is delivered again on the next launch. Apple says a transaction stays unfinished until you call `finish()` ([Apple](https://developer.apple.com/documentation/storekit/transaction/unfinished)), and for consumables that can block the next purchase.
3. **Calling `finish()` too early.** If you finish before your server records the purchase and the request fails, StoreKit will not send the transaction again. Finish after the server says yes.
4. **Two listeners.** If your own code and an SDK both iterate `Transaction.updates` and both call `finish()`, they race. Pick one owner, as the next section explains.
5. **Expecting updates while the app is closed.** The stream only runs while your app runs. A subscription that renews or is refunded overnight shows up on the next launch, or at your server right away if you have one.

## Do you need a server too?<a class="h-anchor" href="#do-you-need-a-server-too" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-you-need-a-server-too}

For one app on one platform with one subscription, the listener plus `currentEntitlements` is enough to ship. A server earns its place when you need any of these:

- **Access on the web or Android** for a customer who bought on iOS. The device cannot tell your other platforms.
- **Events while the app is closed.** Apple sends App Store Server Notifications to your server for renewals, billing problems, refunds and more, in real time. Our [App Store Server Notifications V2 guide](/blog/app-store-server-notifications-v2) lists every type.
- **Revenue charts and webhooks** to your own backend, CRM or analytics.
- **Checks you trust.** Apple's documentation suggests verifying the signed transaction on your server "for the most control and security" ([Apple](https://developer.apple.com/documentation/storekit/verificationresult)).

Our post on [server-side receipt validation](/blog/server-side-receipt-validation) shows what a server does with each signed transaction, and [StoreKit 2 vs RevenueCat](/blog/storekit-2-vs-revenuecat) compares building it yourself with using a backend.

## What changes with the RevenueCat SDK or FullRevenue<a class="h-anchor" href="#what-changes-with-the-revenuecat-sdk-or-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-changes-with-the-revenuecat-sdk-or-fullrevenue}

If your app uses the RevenueCat SDK, or the FullRevenue SDK built from it, you do not write this listener. The SDK observes `Transaction.updates` itself; the source comment says it receives renewals, purchases made on other devices and purchases from SwiftUI's paywalls ([source](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Purchasing/StoreKit2/StoreKit2TransactionListener.swift)). It posts each transaction to the backend and, by default, finishes it after the backend accepts it. Your code reads the result:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> RevenueCat</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Once, at launch.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// Anywhere you need to know about changes, including ones from Transaction.updates.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">for</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> customerInfo </span><span style="color:var(--code-keyword)">in</span><span style="color:var(--code-fg)"> Purchases.shared.customerInfoStream </span><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">    let</span><span style="color:var(--code-fg)"> isPro </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> customerInfo.entitlements</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]?</span><span style="color:var(--code-fg)">.isActive </span><span style="color:var(--code-punct)">==</span><span style="color:var(--code-constant)"> true</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">    // Update your UI.</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

Do not add your own `finish()` calls next to the SDK. If you must keep your own StoreKit code, configure the SDK with `purchasesAreCompletedBy: .myApp` so your code owns `finish()` and the SDK only records the purchase.

The FullRevenue SDK's code imports `RevenueCat` because it is built from RevenueCat's MIT-licensed SDK, and it needs no RevenueCat account. It sends everything to FullRevenue, an open-source backend that verifies each signed transaction with Apple, receives App Store Server Notifications while the app is closed, and turns both into one entitlement your app, your web app and your Android app can read. A real App Store sandbox purchase has run end to end against FullRevenue Cloud on a physical iPhone. See the [iOS SDK guide](/docs/sdks/ios) and the [App Store setup](/docs/guides/app-store).

**Switching from RevenueCat?** Keep your SDK and change one line: point its proxy URL at FullRevenue. The [migration guide](/docs/migrate) covers importing your customers, and the [RevenueCat comparison](https://up.vocostar.com/compare/fullrevenue-vs-revenuecat) and [fee calculator](https://up.vocostar.com/tools/revenuecat-fee-calculator) cover cost. See [pricing](https://up.vocostar.com/pricing) for FullRevenue's plans.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### Where should I start the Transaction.updates listener?<a class="h-anchor" href="#where-should-i-start-the-transactionupdates-listener" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-should-i-start-the-transactionupdates-listener}

In your app's entry point, before any screen appears: in your `App` struct's `init()` or in `application(_:didFinishLaunchingWithOptions:)`. Apple says to start it as soon as the app launches, because unfinished transactions arrive once right after launch ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)).

### Why doesn't Transaction.updates fire after a purchase?<a class="h-anchor" href="#why-doesnt-transactionupdates-fire-after-a-purchase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-doesnt-transactionupdates-fire-after-a-purchase}

A purchase made inside your app on the same device returns from `purchase()` as `.success` and does not also arrive on the stream ([Apple](https://developer.apple.com/documentation/storekit/transaction/updates)). Handle it in your purchase code, with the same function your listener uses.

### What is the difference between Transaction.updates and Transaction.unfinished?<a class="h-anchor" href="#what-is-the-difference-between-transactionupdates-and-transactionunfinished" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-difference-between-transactionupdates-and-transactionunfinished}

`Transaction.updates` delivers new and changed transactions while the app runs, plus unfinished ones once at launch. `Transaction.unfinished` lets you read the unfinished ones again at any time ([Apple](https://developer.apple.com/documentation/storekit/transaction/unfinished)).

### Do I need to call finish() for subscriptions?<a class="h-anchor" href="#do-i-need-to-call-finish-for-subscriptions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-need-to-call-finish-for-subscriptions}

Yes. Every transaction stays unfinished until you call `finish()`, whatever the product type ([Apple](https://developer.apple.com/documentation/storekit/transaction/unfinished)). Call it after you grant access. If you use the RevenueCat SDK, it finishes for you unless you set `purchasesAreCompletedBy` to `.myApp`.

### How do I test Transaction.updates?<a class="h-anchor" href="#how-do-i-test-transactionupdates" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-test-transactionupdates}

In Xcode, use a StoreKit configuration file and the transaction manager to approve Ask to Buy requests, refund purchases and speed up renewals while the app runs. On a device, use a sandbox account. Our [sandbox testing guide](/blog/sandbox-testing-in-app-purchases) shows each step.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
