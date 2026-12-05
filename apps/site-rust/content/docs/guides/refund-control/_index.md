+++
title = "How do I answer Apple refund requests with Refund Control?"
description = "Refund Control answers Apple's CONSUMPTION_REQUEST within 12 hours with consumption information and your refund preference, chosen by ordered policies on customer\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "refund-control"
path = "/docs/guides/refund-control"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I answer Apple refund requests with Refund Control? {#how-do-i-answer-apple-refund-requests-with-refund-control}

When a customer asks Apple for a refund, Apple sends your server a `CONSUMPTION_REQUEST` notification and gives you 12 hours to answer with **consumption information**: how long the customer has used the app, how much they spent, whether they used what they bought, and whether you prefer Apple to grant the refund. Apple uses the answer when it decides. **Refund Control sends that answer for you**, using rules you set once.

## Before you start<a class="h-anchor" href="#before-you-start" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#before-you-start}
1. Connect the App Store with the app's **In-App Purchase key** and turn on **App Store Server Notifications** (version 2). See [Connect the App Store](/docs/guides/app-store). FullRevenue sends the answer with the same key.
2. Make sure your terms or privacy policy tell customers that you share this data with Apple. Apple requires the customer's consent ([Send Consumption Information](https://developer.apple.com/documentation/appstoreserverapi/send-consumption-information)), and FullRevenue sends nothing until you confirm it.

## Set the policies<a class="h-anchor" href="#set-the-policies" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#set-the-policies}
Open **Lifecycle > Refund control**.

1. Tick **Customers agreed to share consumption data with Apple**.
2. Add policies from the four templates:
   - **First purchase date**: customers whose first purchase was recent, for example within 7 days.
   - **Platform**: customers on a platform, for example iOS.
   - **Recent renewal**: customers who renewed or converted from a free trial in the last 24 hours. Many accidental renewals are refunded; this is where you usually prefer a refund.
   - **Create your own**: any condition the audience builder knows (country, app user ID, email, media source, campaign, spend, custom attributes and more), in groups.
3. Pick each policy's **refund preference**:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Preference</th>
<th>What Apple gets</th>
</tr>
</thead>
<tbody>
<tr>
<td>Prefer full refund</td>
<td>Consumption information with <code>refundPreference</code> <code>GRANT_FULL</code></td>
</tr>
<tr>
<td>Prefer prorated refund</td>
<td>Consumption information with <code>refundPreference</code> <code>GRANT_PRORATED</code>, so Apple refunds the unused part (rules below)</td>
</tr>
<tr>
<td>Prefer no refund</td>
<td>Consumption information with <code>refundPreference</code> <code>DECLINE</code></td>
</tr>
<tr>
<td>Send consumption data only</td>
<td>Consumption information with no <code>refundPreference</code></td>
</tr>
<tr>
<td>Do not respond</td>
<td>Nothing</td>
</tr>
</tbody>
</table></div>

4. Drag the policies into order. The first policy whose conditions match the customer decides; the **default policy** covers everyone else. Each card shows how many of your customers it would decide for.
5. Select **Save**. **Cancel** throws your changes away.

## What FullRevenue sends<a class="h-anchor" href="#what-fullrevenue-sends" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-fullrevenue-sends}
Apple's notification does not name a version, so FullRevenue follows Apple's rule ([changelog, version 1.19](https://developer.apple.com/documentation/appstoreserverapi/app-store-server-api-changelog)): purchases made through the Advanced Commerce API get **Send Consumption Information V1**, and every other purchase gets **Send Consumption Information** (V2). FullRevenue tells them apart by the `advancedCommerceInfo` field of the signed transaction. `GET /v2/projects/{project_id}/refund_requests` shows which one each answer used in `consumption_version`.

### Most purchases: Send Consumption Information<a class="h-anchor" href="#most-purchases-send-consumption-information" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#most-purchases-send-consumption-information}
FullRevenue sends `PUT https://api.storekit.apple.com/inApps/v2/transactions/consumption/{transactionId}` (the sandbox host for sandbox purchases) with Apple's [`ConsumptionRequest`](https://developer.apple.com/documentation/appstoreserverapi/consumptionrequest):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>How it is set</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>customerConsented</code></td>
<td><code>true</code> (only sent after you confirm consent)</td>
</tr>
<tr>
<td><code>consumptionPercentage</code></td>
<td>How much the customer used, in thousandths of a percent (40% is <code>40000</code>). Prepaid (non-renewing) subscriptions: the share of the period that has passed, using the product's duration from your catalog, because Apple's transaction has no expiry date for them. Consumables that grant an in-app currency: the share of this purchase's currency that is spent, counting the oldest coins as spent first. Lifetime purchases: <code>0</code> when the customer never opened the app after buying. Left out when FullRevenue cannot tell, and always left out for auto-renewable subscriptions, because Apple works that out from the time passed</td>
</tr>
<tr>
<td><code>deliveryStatus</code></td>
<td><code>DELIVERED</code>: FullRevenue granted the purchase</td>
</tr>
<tr>
<td><code>refundPreference</code></td>
<td>From the policy (table above)</td>
</tr>
<tr>
<td><code>sampleContentProvided</code></td>
<td><code>true</code> when the customer had a free trial of the product</td>
</tr>
</tbody>
</table></div>

A prorated refund follows Apple's [`refundPreference` rules](https://developer.apple.com/documentation/appstoreserverapi/refundpreference):
- An auto-renewable subscription gets `GRANT_PRORATED` with no percentage.
- Other products need a percentage between 0% and 100%. When nothing was used, FullRevenue sends `GRANT_FULL`. When everything was used, there is nothing left to refund, so it sends `DECLINE`. When the use is unknown, it sends the consumption data with no preference.

### Advanced Commerce API purchases: Send Consumption Information V1<a class="h-anchor" href="#advanced-commerce-api-purchases-send-consumption-information-v1" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#advanced-commerce-api-purchases-send-consumption-information-v1}
For these, FullRevenue builds Apple's `ConsumptionRequestV1` from its own records. V1 has no prorated option, so **Prefer prorated refund** is sent as "prefer to grant" (`refundPreference` 1):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>How it is set</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>customerConsented</code></td>
<td><code>true</code> (only sent after you confirm consent)</td>
</tr>
<tr>
<td><code>consumptionStatus</code></td>
<td>Subscriptions: 3 when the period is over, 2 when the customer opened the app after buying, 1 when they never did. Lifetime purchases: 2 or 1 the same way. Consumables that grant an in-app currency: 3 when the balance is spent, 2 when part is spent, 1 when none is. Other consumables: 0</td>
</tr>
<tr>
<td><code>platform</code></td>
<td>1 for Apple platforms, 2 for others, from the customer's last seen platform</td>
</tr>
<tr>
<td><code>sampleContentProvided</code></td>
<td><code>true</code> when the customer had a free trial of the product</td>
</tr>
<tr>
<td><code>deliveryStatus</code></td>
<td>0: FullRevenue granted the purchase</td>
</tr>
<tr>
<td><code>appAccountToken</code></td>
<td>From the transaction, or empty</td>
</tr>
<tr>
<td><code>accountTenure</code></td>
<td>Days since the customer was first seen, in Apple's buckets</td>
</tr>
<tr>
<td><code>playTime</code></td>
<td>0, unless your app sets the custom attribute <code>fr_play_time_minutes</code></td>
</tr>
<tr>
<td><code>lifetimeDollarsPurchased</code>, <code>lifetimeDollarsRefunded</code></td>
<td>The customer's USD purchases and refunds, in Apple's buckets</td>
</tr>
<tr>
<td><code>userStatus</code></td>
<td>1 for a known customer; set the custom attribute <code>fr_user_status</code> to <code>suspended</code>, <code>terminated</code> or <code>limited</code> to say otherwise</td>
</tr>
<tr>
<td><code>refundPreference</code></td>
<td>Full refund 1, no refund 2, consumption data only 0</td>
</tr>
</tbody>
</table></div>

If Apple's API fails, FullRevenue retries after 5 minutes, 15 minutes and then every hour, and stops 5 minutes before the 12-hour deadline. A repeated notification for the same purchase is never answered twice.

## Outcomes and the cards<a class="h-anchor" href="#outcomes-and-the-cards" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#outcomes-and-the-cards}
Apple tells you the result: `REFUND` when it refunds, `REFUND_DECLINED` when it does not. The cards at the top show the last 28 days:
- **Refund rate**: approved requests divided by decided requests.
- **Refund request amount** and **Refund requests**, each switchable between declined and approved.

The table below lists each request with the policy used, whether the answer went out, and the outcome. The same data is in the API: `GET /v2/projects/{project_id}/refund_requests` and `GET /v2/projects/{project_id}/refund_control/stats` ([API reference](/docs/api/extensions#refund-control)).

## Google Play, Stripe and Amazon<a class="h-anchor" href="#google-play-stripe-and-amazon" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-play-stripe-and-amazon}
Google Play has no consumption API: a customer's refund or a chargeback arrives as a voided purchase, and there is nothing to answer. FullRevenue records it as an approved refund request (with the policy that would have applied), so the cards cover every store. Stripe and Amazon refunds are recorded the same way.
