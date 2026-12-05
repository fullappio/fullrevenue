+++
title = "Apple refund requests: CONSUMPTION_REQUEST and how to answer it"
description = "When a customer asks Apple for a refund, you get 12 hours to send consumption information. See what CONSUMPTION_REQUEST asks, what to send and Refund Control."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "apple-refund-requests-consumption-info"
path = "/blog/apple-refund-requests-consumption-info"
active_nav = "/blog"
og_type = "article"
image = "og/blog/apple-refund-requests-consumption-info.png"
image_width = 1200
image_height = 630
image_alt = "Apple refund requests: CONSUMPTION_REQUEST and how to answer it"
modified = "2026-11-23"
+++


# Apple refund requests: CONSUMPTION_<wbr>REQUEST and how to answer it {#apple-refund-requests-consumption_request-and-how-to-answer-it}

When a customer asks Apple for a refund on an in-app purchase, Apple sends your server a `CONSUMPTION_REQUEST` notification. You have 12 hours to answer by calling the App Store Server API's Send Consumption Information endpoint, but only if the customer agreed to share their data. Apple weighs your answer, including your refund preference, with other factors, then decides. It tells you the result with a `REFUND` or `REFUND_DECLINED` notification.

![Timeline: a customer asks Apple for a refund, Apple sends CONSUMPTION_REQUEST, the developer answers within 12 hours, and Apple grants or declines the refund](/blog/assets/apple-refund-requests-consumption-info/cover.svg)

This post follows Apple's [Send Consumption Information](https://developer.apple.com/documentation/appstoreserverapi/send-consumption-information) documentation, read on October 1, 2026.

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Trigger:** a customer starts a refund request with Apple. Apple sends the `CONSUMPTION_REQUEST` notification type to your App Store Server Notifications V2 URL.
- **Deadline:** Apple says to respond within 12 hours of receiving the `CONSUMPTION_REQUEST` notification.
- **Condition:** answer only if the customer gave consent. If not, Apple says not to respond.
- **Effect:** the App Store uses your information to inform its refund decision. It is one input, not a veto.
- **Outcome:** a `REFUND` notification when Apple refunds, `REFUND_DECLINED` when it does not.
- **Automate it:** FullRevenue's Refund Control sends the answer from rules you set once.

## How the flow works<a class="h-anchor" href="#how-the-flow-works" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-the-flow-works}

1. The customer asks for a refund. Apple documents several in-app entry points, `beginRefundRequest` among them.
2. Apple sends `CONSUMPTION_REQUEST` to your server. Apple's [notification type list](https://developer.apple.com/documentation/appstoreservernotifications/notificationtype) describes it as the customer initiating a refund request and the App Store requesting consumption data.
3. Your server decodes the signed payload and reads the transaction ID. See [App Store Server Notifications V2](https://up.vocostar.com/blog/app-store-server-notifications-v2) for how to verify the payload.
4. You call `PUT` on the Send Consumption Information endpoint with the transaction ID. Apple answers `202` when it received the data.
5. Apple decides. If it refunds, you receive `REFUND`. If not, `REFUND_DECLINED`.

Apple's endpoint answers `202` on success, `400` for an invalid request, `401` for a bad JWT, `404` when the transaction ID is not found, `429` over the rate limit and `500` for a server error to retry.

## Two versions of the endpoint<a class="h-anchor" href="#two-versions-of-the-endpoint" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#two-versions-of-the-endpoint}

Apple documents two request bodies, and you should know which one you use.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Send Consumption Information V1</th>
<th>Send Consumption Information (current)</th>
</tr>
</thead>
<tbody>
<tr>
<td>Path</td>
<td><code>PUT /inApps/v1/transactions/consumption/{transactionId}</code></td>
<td><code>PUT /inApps/v2/transactions/consumption/{transactionId}</code></td>
</tr>
<tr>
<td>Products</td>
<td>Consumables and auto-renewable subscriptions</td>
<td>Any product type, including non-consumables and non-renewing subscriptions</td>
</tr>
<tr>
<td>Refund preference</td>
<td>Numbers 0 to 3</td>
<td><code>GRANT_FULL</code>, <code>GRANT_PRORATED</code> or <code>DECLINE</code></td>
</tr>
<tr>
<td>Usage data</td>
<td>Status, play time, account tenure, lifetime dollars, user status</td>
<td>A <code>consumptionPercentage</code> in milliunits, plus delivery status</td>
</tr>
</tbody>
</table></div>

Sources: the [V1 endpoint](https://developer.apple.com/documentation/appstoreserverapi/send-consumption-information-v1), the [current endpoint](https://developer.apple.com/documentation/appstoreserverapi/send-consumption-information) and the [`ConsumptionRequest`](https://developer.apple.com/documentation/appstoreserverapi/consumptionrequest) body. Apple's [changelog](https://developer.apple.com/documentation/appstoreserverapi/app-store-server-api-changelog) (version 1.19, December 2025) says to use the current endpoint for every In-App Purchase that does not use the Advanced Commerce API, and the current endpoint refuses Advanced Commerce purchases. FullRevenue's Refund Control follows that rule: V1 only when the signed transaction has `advancedCommerceInfo`, the current endpoint otherwise.

## Consent comes first<a class="h-anchor" href="#consent-comes-first" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#consent-comes-first}

Apple is firm that you must obtain valid consent from the customer before sharing their personal data through this API, and that you, the developer, are solely responsible for getting it. Apple's guidance:

- Valid consent is freely given, specific, informed and unambiguous.
- Tell customers that you will give Apple some of their data to help review refund requests, and that they can withdraw consent at any time.
- Opt-in is a higher standard than opt-out.
- Do not use the App Tracking Transparency prompt for this consent. Apple says the two are unrelated.
- Answer your privacy label questions about the data you share.

The API rejects a `customerConsented` value other than `true` with HTTP 400. If you have no consent, send nothing.

Put the wording in your terms or privacy policy, and ideally in your onboarding. Apple cannot advise on the legal wording for your region. Ask a lawyer.

## The V1 fields Apple wants<a class="h-anchor" href="#the-v1-fields-apple-wants" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-v1-fields-apple-wants}

All of these are required in a V1 body except `refundPreference`:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>What it says</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>customerConsented</code></td>
<td>Must be <code>true</code></td>
</tr>
<tr>
<td><code>consumptionStatus</code></td>
<td>0 undeclared, 1 not consumed, 2 partially consumed, 3 fully consumed</td>
</tr>
<tr>
<td><code>deliveryStatus</code></td>
<td>0 delivered and working, 1 quality issue, 2 wrong item, 3 server outage, 4 in-game currency change, 5 other</td>
</tr>
<tr>
<td><code>platform</code></td>
<td>The platform on which the customer used the purchase</td>
</tr>
<tr>
<td><code>playTime</code></td>
<td>Engagement buckets from 0 to 7: 0 undeclared, 1 is 0 to 5 minutes, up to 7 for over 16 days</td>
</tr>
<tr>
<td><code>accountTenure</code></td>
<td>The age of the customer's account</td>
</tr>
<tr>
<td><code>lifetimeDollarsPurchased</code></td>
<td>Total USD of purchases across platforms, in buckets</td>
</tr>
<tr>
<td><code>lifetimeDollarsRefunded</code></td>
<td>Total USD of refunds, in buckets</td>
</tr>
<tr>
<td><code>sampleContentProvided</code></td>
<td><code>true</code> if you offered a free sample or trial first</td>
</tr>
<tr>
<td><code>appAccountToken</code></td>
<td>The UUID from the notification's transaction, or an empty string</td>
</tr>
<tr>
<td><code>userStatus</code></td>
<td>The status of the customer's account</td>
</tr>
<tr>
<td><code>refundPreference</code></td>
<td>0 undeclared, 1 you prefer a refund, 2 you prefer no refund, 3 no preference</td>
</tr>
</tbody>
</table></div>

For any field you would rather not provide, Apple allows an "undeclared" value, such as 0, or an empty string for `appAccountToken`.

## Your preference is a nudge<a class="h-anchor" href="#your-preference-is-a-nudge" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#your-preference-is-a-nudge}

Apple says your refund preference is one of several factors it weighs. It will not follow it blindly. Think about what is true and use it honestly:

- **A renewal the customer did not notice**, such as a trial that converted yesterday and was never opened. Preferring a refund is fair, and it keeps a customer you would lose anyway from becoming a chargeback or a bad review.
- **A customer who used the product heavily** over weeks. Sending real usage with a decline preference is fair.
- **A server outage on your side.** Say so in `deliveryStatus` and prefer a refund.

Do not misstate facts. The consumption data comes from your records, and it is shared under the customer's consent.

## Answer automatically with Refund Control<a class="h-anchor" href="#answer-automatically-with-refund-control" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#answer-automatically-with-refund-control}

Writing the notification handler, the JWT, the bucket mapping and the retry logic is real work and a lasting maintenance cost. FullRevenue's [Refund Control](https://up.vocostar.com/docs/guides/refund-control) does it with rules.

![FullRevenue Refund Control page with policy cards, refund rate and request tables](/blog/assets/apple-refund-requests-consumption-info/refund-control.png)

**Before you start.** Connect the App Store with the app's In-App Purchase key and turn on Version 2 notifications ([guide](https://up.vocostar.com/docs/guides/app-store)). FullRevenue sends the answer with the same key. Make sure your terms tell customers that you share this data with Apple. FullRevenue sends nothing until you confirm consent in the dashboard.

**Set the policies.** Open **Lifecycle, Refund control**.

1. Tick **Customers agreed to share consumption data with Apple**.
2. Add policies from the templates: **First purchase date** (for example within 7 days), **Platform**, **Recent renewal** (renewed or converted from a trial in the last 24 hours), or **Create your own** from the audience builder (country, spend, email, attributes and more).
3. Pick each policy's **refund preference**.
4. Drag the policies into order and save.

![Policies are checked in order: the first one whose conditions match the customer decides, and the default policy covers everyone else](/blog/assets/apple-refund-requests-consumption-info/policy-order.svg)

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
<td>Consumption information with <code>refundPreference</code> <code>GRANT_PRORATED</code>, so Apple refunds the unused part</td>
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

The first policy whose conditions match the customer decides. The **default policy** covers everyone else. Each card shows how many of your customers it would decide for.

**What FullRevenue fills in from its own records** (the current endpoint):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>How it is set</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>consumptionPercentage</code></td>
<td>Prepaid subscriptions: the share of the period passed, from the product's duration. Consumables that grant an in-app currency: the share of that purchase's currency spent, oldest coins first. Left out for auto-renewable subscriptions (Apple computes it) and when FullRevenue cannot tell</td>
</tr>
<tr>
<td><code>deliveryStatus</code></td>
<td><code>DELIVERED</code>, because FullRevenue granted the purchase</td>
</tr>
<tr>
<td><code>sampleContentProvided</code></td>
<td><code>true</code> when the customer had a free trial</td>
</tr>
<tr>
<td><code>refundPreference</code></td>
<td>From the policy</td>
</tr>
</tbody>
</table></div>

Advanced Commerce purchases get the V1 body instead, with the V1 fields above filled from the customer's history. The [Refund Control guide](https://up.vocostar.com/docs/guides/refund-control) lists every rule.

If Apple's API fails, FullRevenue retries after 5 minutes, 15 minutes and then every hour, and stops 5 minutes before the 12-hour deadline. A repeated notification for the same purchase is never answered twice.

**See the results.** Cards show the last 28 days: refund rate (approved divided by decided), refund request amount and request counts, split by approved and declined. A table lists each request with its policy, whether the answer went out and the outcome. The same data is in the API at `GET /v2/projects/{project_id}/refund_requests`.

**Other stores.** Google Play has no consumption API. A refund or chargeback arrives as a voided purchase and there is nothing to answer, so FullRevenue records it as an approved refund request and the cards cover every store. Stripe and Amazon refunds are recorded the same way.

Watch your first few requests in the table, and check that each one shows as answered before its deadline.

## Build your own handler<a class="h-anchor" href="#build-your-own-handler" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#build-your-own-handler}

If you prefer to write it, the pieces are:

1. Verify the notification (see the V2 post) and branch on `notificationType === "CONSUMPTION_REQUEST"`.
2. Return 200 at once, then process from a queue.
3. Look up the customer by `appAccountToken` or the original transaction ID, and compute the fields from your records.
4. Sign an ES256 JWT with your In-App Purchase key ([JWT rules](https://developer.apple.com/documentation/appstoreserverapi/generating-json-web-tokens-for-api-requests): `aud` is `appstoreconnect-v1`, valid for up to 60 minutes).
5. `PUT` the body to the endpoint. Retry on 5xx and 429, with a stop before the 12-hour limit.
6. Store the outcome from `REFUND` and `REFUND_DECLINED` so you can measure what your answers achieve.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. [Create an account](https://up.vocostar.com/signup) and add your App Store app, with its In-App Purchase key.
2. Set the notification URL in App Store Connect as Version 2, for production and sandbox.
3. Add the consent wording to your terms, then tick the consent box in **Lifecycle, Refund control**.
4. Create your policies, with a default policy last.
5. Watch the **Refund requests** table for your first requests.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup)

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### How long do I have to respond to a CONSUMPTION_REQUEST?<a class="h-anchor" href="#how-long-do-i-have-to-respond-to-a-consumption_request" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-long-do-i-have-to-respond-to-a-consumption_request}

12 hours from the notification, per Apple's documentation. FullRevenue stops its retries 5 minutes before that deadline.

### Do I have to respond to refund requests?<a class="h-anchor" href="#do-i-have-to-respond-to-refund-requests" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-i-have-to-respond-to-refund-requests}

No. Apple says to respond only when the customer consented to share data, and the response is optional otherwise. Apple uses your answer as one input to its decision, so ignoring it means Apple decides without your data.

### Will Apple follow my refund preference?<a class="h-anchor" href="#will-apple-follow-my-refund-preference" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#will-apple-follow-my-refund-preference}

Not necessarily. Apple says your preference is one of a variety of factors. Use it honestly and measure the outcomes through `REFUND` and `REFUND_DECLINED`.

### What does REFUND_DECLINED mean?<a class="h-anchor" href="#what-does-refund_declined-mean" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-refund_declined-mean}

Apple declined the refund request. It is the notification you get when a request that you may have answered ends without a refund. Apple's list of types defines it as the App Store declining a refund request.

### Does Google Play have the same flow?<a class="h-anchor" href="#does-google-play-have-the-same-flow" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-google-play-have-the-same-flow}

No. Google Play has no consumption API. Refunds and chargebacks arrive as voided purchases and there is nothing to answer.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
