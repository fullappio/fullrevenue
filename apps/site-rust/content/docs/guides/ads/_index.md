+++
title = "Ads | FullRevenue Docs"
description = "Ad revenue from the RevenueCat SDK's ad events in US dollars next to subscription revenue, with eCPM and breakdowns."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "ads"
path = "/docs/guides/ads"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Ads {#ads}

FullRevenue shows the money your app makes from ads next to the money it makes from subscriptions, in US dollars, from the ad events the RevenueCat SDK already sends. It also verifies rewarded ads on the server: AdMob tells FullRevenue that a customer watched the ad, a reward rule grants in-app currency or a few days of access, and your app only asks whether it went through.

You need nothing on the server to start. The dashboard has three pages:
- **Ads > Overview**: ad revenue, impressions, eCPM, clicks and the ad share of revenue.
- **Ads > Rewards**: the AdMob callback URL, reward rules, a test reward and the rewards ledger.
- **Integrations > Google AdMob** (optional): sign in with Google to load your ad unit names.

## Track ad events<a class="h-anchor" href="#track-ad-events" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#track-ad-events}
Ad revenue reaches FullRevenue through the SDK's ad tracker, which posts ad events to `POST /v1/events` at your proxy URL, in the same batches as paywall events. Your app keeps its SDK and its code.

1. Point the SDK at FullRevenue (see [Connect your app](/docs/getting-started/connect-your-app)).
   - **iOS:** the stock SDK sends ad events to the proxy URL.
   - **Android:** the stock SDK sends ad events to RevenueCat's hosts even with a proxy URL. Use the [FullRevenue Android fork](/docs/sdks/android), which sends them to your server.
2. Report the ads your app shows, in one of two ways:
   - **RevenueCat's AdMob adapter** tracks loads, impressions, clicks and revenue for you: [purchases-ios-admob](https://github.com/RevenueCat/purchases-ios/tree/main/AdapterSDKs/RevenueCatAdMob) on iOS and [purchases-admob](https://github.com/RevenueCat/purchases-android/tree/main/feature/admob) on Android.
   - **Any other network or mediator** (AppLovin MAX, ironSource and the rest): call the ad tracker yourself from the network's callbacks.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// iOS 15+: report the revenue of one impression from the mediator's paid-event callback.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.shared.adTracker.</span><span style="color:var(--code-function)">trackAdRevenue</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">AdRevenue</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    networkName</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">AdMob</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">mediatorName</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .adMob, </span><span style="color:var(--code-function)">adFormat</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .rewarded, </span><span style="color:var(--code-function)">placement</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">level_end</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">,</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    adUnitId</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">ca-app-pub-3940256099942544/5224354917</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">impressionId</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> impressionId,</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    revenueMicros</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 12_500</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">currency</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">USD</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">precision</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .exact</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">))</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Android: the same with the FullRevenue fork.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.sharedInstance.adTracker.</span><span style="color:var(--code-function)">trackAdRevenue</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-function)">AdRevenueData</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    networkName </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)"> "AdMob"</span><span style="color:var(--code-fg)">, mediatorName </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> AdMediatorName.AD_MOB, adFormat </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> AdFormat.REWARDED, placement </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)"> "level_end"</span><span style="color:var(--code-fg)">,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    adUnitId </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)"> "ca-app-pub-3940256099942544/5224354917"</span><span style="color:var(--code-fg)">, impressionId </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> impressionId,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    revenueMicros </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-constant)"> 12_500</span><span style="color:var(--code-fg)">, currency </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)"> "USD"</span><span style="color:var(--code-fg)">, precision </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> AdRevenuePrecision.EXACT,</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">))</span></span></code></pre></div>

The tracker also has `trackAdLoaded`, `trackAdFailedToLoad`, `trackAdDisplayed` and `trackAdOpened`. FullRevenue stores these event types:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>SDK event</th>
<th>What it counts</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>rc_ads_ad_revenue</code></td>
<td>Revenue of one impression: <code>revenue_micros</code> (millionths of <code>currency</code>), <code>precision</code> (<code>exact</code>, <code>publisher_defined</code>, <code>estimated</code> or <code>unknown</code>)</td>
</tr>
<tr>
<td><code>rc_ads_ad_displayed</code></td>
<td>One impression</td>
</tr>
<tr>
<td><code>rc_ads_ad_opened</code></td>
<td>One click</td>
</tr>
<tr>
<td><code>rc_ads_ad_loaded</code>, <code>rc_ads_ad_failed_to_load</code></td>
<td>Loads and failed loads, for the fill rate</td>
</tr>
<tr>
<td><code>rc_ads_ad_reward_sdk_*</code></td>
<td>The SDK's own record of a rewarded ad's verification</td>
</tr>
</tbody>
</table></div>

Each event carries the network (`network_name`), the mediator (`mediator_name`: `AdMob`, `AppLovin` or any name), the format (`banner`, `interstitial`, `rewarded`, `rewarded_interstitial`, `native`, `app_open` or `other`), the placement you choose, the ad unit id and an impression id. Each event id is stored once, so a batch the SDK sends twice is not counted twice.

**Sandbox:** the iOS SDK marks sandbox and TestFlight builds, and every Test Store app is sandbox. Sandbox ad events never mix with production: the Overview shows one environment at a time.

## What the Overview shows<a class="h-anchor" href="#what-the-overview-shows" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-overview-shows}
Open **Ads > Overview**. Pick the period (7, 28 or 90 days, or 12 months; whole UTC days ending today), an app, and **Sandbox data** to see sandbox events instead of production.

**Cards**, each with the change from the previous period of the same length:
- **Ad revenue:** the sum of `revenue_micros` ÷ 1,000,000 of the revenue events, converted to US dollars at the rate of each event's day. The rates are the same as [Charts](/docs/guides/charts) use. Revenue in a currency without a rate counts as 0 and is listed as unconverted in the API answer.
- **Impressions:** displayed events. Some networks send only one revenue event per impression and no displayed events; then each revenue event counts as one impression, so eCPM stays a real number.
- **eCPM:** ad revenue ÷ impressions × 1,000.
- **Clicks**, with the **CTR** (clicks ÷ impressions).
- **Ad share of revenue:** ad revenue ÷ (ad revenue + subscription revenue).
- **Subscription revenue:** purchases, renewals and one-time purchases made in the period, in US dollars, minus refunds, for the same environment and app.

**Daily chart:** ad revenue, impressions or eCPM per day, or **With subscriptions** to stack ad revenue and subscription revenue.

**Breakdown table:** ad revenue, impressions, eCPM, clicks and share of ad revenue by **Network**, **Format**, **Placement**, **Ad unit** or **Mediator**. Ad units show their AdMob names once you [connect AdMob](#admob).

The same numbers per day, plus fill rate, ad-monetized customers and ARPDAU, are on the [Ads charts](/docs/guides/charts#ads). Before your first ad event, the page shows three steps instead: add the SDK ad adapter, explore your ad analytics, and connect AdMob.

## Rewarded ads<a class="h-anchor" href="#rewarded-ads" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#rewarded-ads}
Rewarded ads are verified by the ad network's server, not by the app. A modified app cannot grant itself a reward, because only a callback signed by Google does.

How one reward goes, start to finish:
1. The rewarded ad loads. Your app asks the SDK for a **reward verification token** and passes it to AdMob's server-side verification options.
2. The customer watches the ad. AdMob calls FullRevenue's callback URL with a signed request that carries the token.
3. FullRevenue checks Google's signature, records the reward once, and the first matching **reward rule** grants in-app currency or an entitlement.
4. The SDK polls FullRevenue until the answer is `verified` (with the reward) or `failed`, then refreshes the customer's balances and customer info.

Only AdMob's callback is verified today. AppLovin MAX, ironSource and Unity Ads callbacks are not.

### 1. Paste the callback URL into AdMob<a class="h-anchor" href="#1-paste-the-callback-url-into-admob" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-paste-the-callback-url-into-admob}
Open **Ads > Rewards** and copy the **AdMob callback URL**:
- FullRevenue Cloud: `https://up.vocostar.com/v1/ads/admob/ssv`
- Self-hosted: `<your server>/v1/ads/admob/ssv`, for example `https://fullrevenue.example.com/v1/ads/admob/ssv`

In AdMob, open each rewarded ad unit, turn on **Server-side verification** and paste the URL. AdMob's **Verify URL** button calls it without parameters, and FullRevenue answers 200. One URL serves every project: the token in each callback names the app.

FullRevenue accepts a callback only for **your ad units**: the ones [connecting AdMob](#admob) loads, or an ad unit named on one of your reward rules. Google signs every AdMob account's callbacks with the same keys, and your app key ships inside your app, so without this check someone could send rewards to your project from their own AdMob account. A callback for another ad unit is recorded as failed (`unknown_ad_unit`) and grants nothing.

### 2. Pass the token in your app<a class="h-anchor" href="#2-pass-the-token-in-your-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-pass-the-token-in-your-app}
Call these when the ad has loaded and when its reward callback fires.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// After the rewarded ad loads</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> token </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">generateRewardVerificationToken</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">impressionId</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> impressionId</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> options </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> ServerSideVerificationOptions</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">options.userIdentifier </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> token.appUserID</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">options.customRewardString </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> token.customData</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">rewardedAd.serverSideVerificationOptions </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> options</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// When the ad's reward callback fires</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">pollRewardVerification</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">clientTransactionID</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> token.clientTransactionID</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">if</span><span style="color:var(--code-keyword)"> let</span><span style="color:var(--code-fg)"> gems </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> result.verifiedReward</span><span style="color:var(--code-punct)">?</span><span style="color:var(--code-fg)">.virtualCurrency </span><span style="color:var(--code-punct)">{</span><span style="color:var(--code-function)"> showReward</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">gems.amount</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> }</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// After the rewarded ad loads</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> token </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases.sharedInstance.</span><span style="color:var(--code-function)">generateRewardVerificationToken</span><span style="color:var(--code-fg)">(impressionId)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">rewardedAd.</span><span style="color:var(--code-function)">setServerSideVerificationOptions</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    ServerSideVerificationOptions.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">setUserId</span><span style="color:var(--code-fg)">(token.appUserID)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">setCustomData</span><span style="color:var(--code-fg)">(token.customData)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic">// When the ad's reward callback fires (inside a coroutine)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">val</span><span style="color:var(--code-fg)"> result </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Purchases.sharedInstance.</span><span style="color:var(--code-function)">awaitPollRewardVerification</span><span style="color:var(--code-fg)">(token.clientTransactionId)</span></span></code></pre></div>

On Android without coroutines, call `Purchases.sharedInstance.pollRewardVerification(token.clientTransactionId, callback)`. With RevenueCat's iOS AdMob adapter, `ad.enableRewardVerification()` does these steps for you ([adapter README](https://github.com/RevenueCat/purchases-ios/tree/main/AdapterSDKs/RevenueCatAdMob)).

The token's `customData` is `{"api_key":"<the app's public key>","client_transaction_id":"<a new UUID>","impression_id":"<the impression id>"}`. The user id must be the app user id the token was made for: a reward for one customer never shows up in another customer's poll.

### 3. Add reward rules<a class="h-anchor" href="#3-add-reward-rules" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-add-reward-rules}
A reward rule says what a verified reward grants. Open **Ads > Rewards > New rule**:
- **Grant:**
  - **In-app currency:** the currency (create it under **Product catalog > Virtual currencies** first) and either a **Fixed amount** per reward or the **Network's amount** (AdMob's `reward_amount`) times a **Multiplier**, rounded, at least 1.
  - **Temporary access:** an entitlement for a number of minutes, hours or days (up to 365 days). It is a promotional grant, so customer info, webhooks and integrations see it like any other, and it ends on its own.
- **Only when** (all optional; empty matches everything):
  - **App**.
  - **Ad unit**: the full id (`ca-app-pub-…/5224354917`) or the number AdMob's callback sends (`5224354917`); either form matches.
  - **Reward item**: AdMob's `reward_item`, such as `coins`, ignoring case.

Rules are checked from top to bottom, and **the first rule that matches decides**. Drag rules to reorder them. A turned-off rule is skipped. When no rule matches, the reward is verified with nothing granted, and the SDK reports "verified, no reward". A project can have up to 200 rules.

**Currency rewards** are written to the in-app currency ledger once per reward, so a callback Google sends twice never credits twice. The balance is what `GET /v1/subscribers/{app_user_id}/virtual_currencies` returns, and a `VIRTUAL_CURRENCY_TRANSACTION` webhook goes out with `source: "ad_reward"` (a FullRevenue addition; see [webhook events](/docs/api/webhook-events)).

### 4. Test a reward and read the ledger<a class="h-anchor" href="#4-test-a-reward-and-read-the-ledger" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#4-test-a-reward-and-read-the-ledger}
**Send a test reward** runs the same rules and grants as a real AdMob callback, for an app user ID you enter, without an ad. It is marked sandbox in the ledger, but the currency or access is granted for real. With a secret key, it needs `customer_information:purchases:read_write` as well as the integrations permission.

The **Ledger** lists every verified reward, newest first: when, the customer, the network, the ad unit, AdMob's reward item and amount, the status and what was granted. A reward fails with one of these reasons:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Reason</th>
<th>What happened</th>
<th>What to do</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>unknown_ad_unit</code></td>
<td>The callback's ad unit is not one of the project's</td>
<td><a href="#admob">Connect AdMob</a>, or name the ad unit on a reward rule</td>
</tr>
<tr>
<td><code>missing_user</code></td>
<td>AdMob's callback had no user id</td>
<td>Set <code>userIdentifier</code> (iOS) or <code>setUserId</code> (Android) to the token's <code>appUserID</code></td>
</tr>
<tr>
<td><code>user_mismatch</code></td>
<td>The poll came from a different customer than the reward's user id (the poll answers this, and tells that customer nothing else; the ledger keeps the reward)</td>
<td>Generate the token after the customer logs in, and pass its <code>appUserID</code></td>
</tr>
<tr>
<td><code>grant_failed</code></td>
<td>The matching rule names an in-app currency or entitlement that no longer exists</td>
<td>Fix or delete the rule</td>
</tr>
</tbody>
</table></div>

### What the poll answers<a class="h-anchor" href="#what-the-poll-answers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-poll-answers}
`GET /v1/subscribers/{app_user_id}/ads/reward_verifications/{client_transaction_id}` (or `/v1/customer/ads/reward_verifications/{id}` with a subscriber token). The SDK asks up to 10 times, about a second apart.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Answer</th>
<th>When</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>{"status":"pending"}</code></td>
<td>AdMob has not called yet, or the grant is still being made</td>
</tr>
<tr>
<td><code>{"status":"verified","reward":{"type":"virtual_currency","code":"GEMS","amount":10},"more_rewards":[]}</code></td>
<td>A currency rule matched</td>
</tr>
<tr>
<td><code>{"status":"verified","reward":{"type":"entitlement","identifier":"pro","expires_at":"2026-10-02T12:00:00Z"},"more_rewards":[]}</code></td>
<td>An access rule matched</td>
</tr>
<tr>
<td><code>{"status":"verified","reward":null,"more_rewards":[]}</code></td>
<td>No rule matched</td>
</tr>
<tr>
<td><code>{"status":"failed","failure_reason":"user_mismatch","message":"…"}</code></td>
<td>One of the reasons above</td>
</tr>
</tbody>
</table></div>

### How the callback is checked<a class="h-anchor" href="#how-the-callback-is-checked" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-the-callback-is-checked}
AdMob signs the query string before `&signature=` with ECDSA (P-256, SHA-256). FullRevenue checks it with Google's published keys at `https://www.gstatic.com/admob/reward/verifier-keys.json`, as [Google's server-side verification guide](https://developers.google.com/admob/android/ssv) describes, and fetches the keys again when it sees an unknown key id.
- Only the signed part of the query is read. A query with anything after `key_id`, or with a parameter twice, answers 400.
- A bad signature answers 403 and records nothing.
- When Google's keys cannot be fetched, FullRevenue answers 503 and tries Google again at most once a minute. Google retries callbacks that do not answer 200, so the reward is not lost.
- A network reward amount above 1,000,000,000, and a multiplier rule's result above that, count as 1,000,000,000.
- A callback whose `custom_data` is not a FullRevenue token is answered 200 and ignored, so Google stops retrying it.

## AdMob<a class="h-anchor" href="#admob" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#admob}
Connecting AdMob loads your ad unit names, so the Overview shows "Level end rewarded" instead of `ca-app-pub-…/5224354917`, and tells rewarded-ad verification which ad units are yours. It is optional: ad revenue works without it, and rewarded ads work when each reward rule names its ad unit.

1. **Use a Google OAuth client.** Google requires one to read AdMob data.
   - **FullRevenue Cloud** has one; skip to step 3.
   - **Self-hosted:** set `FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID` and `FULLREVENUE_GOOGLE_OAUTH_CLIENT_SECRET` on the server for every project, or let each project enter its own client on its AdMob page (**Use your own Google OAuth client**).
2. **Create the client** (self-hosted, or a project's own client): in Google Cloud, enable the **AdMob API**, then create an OAuth client of type **Web application** and add this authorized redirect URI: `<API origin>/v1/ads/admob/oauth/callback`, for example `https://fullrevenue.example.com/v1/ads/admob/oauth/callback`. The AdMob page shows the exact URI.
3. **Connect.** Open **Integrations > Google AdMob** and select **Connect with Google**. Sign in with the Google account that has your AdMob account and allow read-only access (scope `https://www.googleapis.com/auth/admob.readonly`). The sign-in link works once, for 10 minutes, and only in the browser that started it: Google sends you back to the AdMob page, which finishes the connection.

FullRevenue stores the refresh token encrypted, lists your AdMob accounts and loads every ad unit (name, format, app), up to 5,000. It loads them again **once a day**; **Refresh now** loads them at once. **Disconnect** deletes the Google tokens and the loaded ad units; ad revenue from the SDK keeps working, and rewarded ads then work only for the ad units named on reward rules.

## Use the API<a class="h-anchor" href="#use-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-the-api}
Every page is an API call with a secret key ([API reference](/docs/api/extensions#ads)). The Overview needs `charts_metrics:overview:read`; rules, the ledger and AdMob need `project_configuration:integrations:read` or `:read_write`; a test reward also needs `customer_information:purchases:read_write`.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/ads/overview?range=28d&#x26;environment=production</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">FULLREVENUE_SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/ads/reward_rules</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">FULLREVENUE_SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Gems for level-end ads","ad_unit_id":"ca-app-pub-3940256099942544/5224354917","kind":"virtual_currency","currency_code":"GEMS","amount":10}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Endpoint</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>GET /v2/projects/{project_id}/ads/overview</code></td>
<td>The Overview's totals, previous period, daily series and breakdowns. <code>range</code>: <code>7d</code>, <code>28d</code> (default), <code>90d</code> or <code>12m</code>; <code>environment</code>: <code>production</code> (default) or <code>sandbox</code>; <code>app_id</code></td>
</tr>
<tr>
<td><code>GET</code>, <code>POST /v2/projects/{project_id}/ads/reward_rules</code></td>
<td>List rules in order; create one (it goes last)</td>
</tr>
<tr>
<td><code>POST</code>, <code>DELETE /v2/projects/{project_id}/ads/reward_rules/{rule_id}</code></td>
<td>Update or turn off a rule; delete it</td>
</tr>
<tr>
<td><code>POST /v2/projects/{project_id}/ads/reward_rules/actions/reorder</code></td>
<td><code>{"rule_ids":[...]}</code>, every rule once, in the new order</td>
</tr>
<tr>
<td><code>GET /v2/projects/{project_id}/ads/reward_verifications?status=&amp;app_user_id=</code></td>
<td>The ledger, newest first, paged</td>
</tr>
<tr>
<td><code>POST /v2/projects/{project_id}/ads/reward_verifications/test</code></td>
<td>A test reward: <code>{"app_user_id":"user_42"}</code>, optionally <code>app_id</code>, <code>ad_unit_id</code>, <code>reward_item</code>, <code>reward_amount</code></td>
</tr>
<tr>
<td><code>GET</code>, <code>DELETE /v2/projects/{project_id}/ads/admob</code></td>
<td>The AdMob connection, its ad units and the URLs to paste; disconnect</td>
</tr>
<tr>
<td><code>POST /v2/projects/{project_id}/ads/admob/connect</code></td>
<td>Google's sign-in URL and a <code>nonce</code> (body: optional <code>client_id</code>, <code>client_secret</code>)</td>
</tr>
<tr>
<td><code>POST /v2/projects/{project_id}/ads/admob/finish</code></td>
<td>Finish the sign-in: <code>{"code","state","nonce"}</code> from the AdMob page (the code arrives in its URL fragment; the nonce is the one <code>connect</code> gave this browser)</td>
</tr>
<tr>
<td><code>POST /v2/projects/{project_id}/ads/admob/refresh</code></td>
<td>Load the ad units now</td>
</tr>
<tr>
<td><code>GET /v1/ads/admob/ssv</code></td>
<td>AdMob's callback (Google calls it; no key)</td>
</tr>
<tr>
<td><code>GET /v1/ads/admob/oauth/callback</code></td>
<td>Google's redirect after sign-in (no key)</td>
</tr>
</tbody>
</table></div>

## How this compares to RevenueCat<a class="h-anchor" href="#how-this-compares-to-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-this-compares-to-revenuecat}
FullRevenue answers the same SDK calls: the ad event names, the reward verification token and the poll's answers come from the RevenueCat SDKs' own code ([purchases-ios](https://github.com/RevenueCat/purchases-ios/tree/main/Sources/Ads), [purchases-android](https://github.com/RevenueCat/purchases-android)). RevenueCat does not publish its callback URL or how it configures rewards, so the callback URL and the reward rules above are FullRevenue's own. Apps that move from RevenueCat paste FullRevenue's callback URL into AdMob and add their rules again.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Charts: Ads](/docs/guides/charts#ads)
- [Integrations](/docs/guides/integrations), including [Apple Search Ads](/docs/guides/integrations#apple-search-ads)
- [Webhooks](/docs/guides/webhooks)
