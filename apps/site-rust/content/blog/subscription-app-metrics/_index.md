+++
title = "Subscription app metrics that matter: MRR, churn, LTV and more"
description = "The subscription app metrics to track: MRR, churn, trial conversion, LTV and refunds. Plain definitions, worked examples, benchmarks and a link to every chart."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "subscription-app-metrics"
path = "/blog/subscription-app-metrics"
active_nav = "/blog"
og_type = "article"
image = "og/blog/subscription-app-metrics.png"
image_width = 1200
image_height = 630
image_alt = "Subscription app metrics that matter: MRR, churn, LTV and more"
modified = "2026-11-23"
+++


# Subscription app metrics that matter: MRR, churn, LTV and more {#subscription-app-metrics-that-matter-mrr-churn-ltv-and-more}

Six numbers tell you whether a subscription app is healthy: monthly recurring revenue (MRR), churn, trial conversion, paywall conversion, lifetime value (LTV) and refund rate. MRR is the monthly price of every paid subscription added up. Churn is the share of subscriptions that ended. Trial conversion is the share of trials that became paid. This post defines each one in plain words, shows a worked example, gives published benchmarks, and links to every chart page so you can see how it is calculated.

Definitions differ between tools. RevenueCat's own charts page says it cannot guarantee its definitions match third-party ones ([RevenueCat](https://www.revenuecat.com/docs/dashboard-and-metrics/charts)). The definitions below are FullRevenue's, listed in the [charts guide](https://up.vocostar.com/docs/guides/charts). Benchmarks come from vendor reports and were checked in October 2026.

![Six subscription metrics: MRR, churn, trial conversion, LTV, refund rate and paywall conversion, each with a one-line definition](/blog/assets/subscription-app-metrics/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **MRR:** every paid subscription's price normalized to one month, added up at the end of the period. Trials count zero.
- **Churn:** paid subscriptions that ended in the period, divided by paid subscriptions active when it started.
- **Trial conversion rate:** customers who started a trial in the period and converted to paid, over all who started one.
- **Paywall conversion:** viewers of a paywall who started a trial or paid.
- **Realized LTV per customer:** revenue from each period's new customers over their first N days, minus refunds, divided by those customers.
- **Refund rate:** paid transactions of a period and the share refunded since.
- **Watch these weekly,** and read the rest when one of them moves.

![FullRevenue's churn chart with demo data](/blog/assets/subscription-app-metrics/churn-rate.png)

## How does the customer journey map to metrics?<a class="h-anchor" href="#how-does-the-customer-journey-map-to-metrics" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-the-customer-journey-map-to-metrics}

Each stage of the journey has one chart that tells you whether people move to the next stage.

![A row of stages: new customer, paywall, trial, paid, with the chart that measures each, and what to read after the purchase](/blog/assets/subscription-app-metrics/journey.svg)

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Stage</th>
<th>Question</th>
<th>Metric</th>
<th>Chart</th>
</tr>
</thead>
<tbody>
<tr>
<td>Install</td>
<td>How many people arrive?</td>
<td>New customers</td>
<td><a href="https://up.vocostar.com/charts/new-customers">New customers</a></td>
</tr>
<tr>
<td>Paywall</td>
<td>Do they see it and act?</td>
<td>Paywall encounter and conversion</td>
<td><a href="https://up.vocostar.com/charts/paywall-conversion-rate">Paywall conversion</a></td>
</tr>
<tr>
<td>Trial</td>
<td>Do trials turn into payers?</td>
<td>Trial conversion rate</td>
<td><a href="https://up.vocostar.com/charts/trial-conversion-rate">Trial conversion rate</a></td>
</tr>
<tr>
<td>Paid</td>
<td>How much comes in each month?</td>
<td>MRR</td>
<td><a href="https://up.vocostar.com/charts/mrr">MRR</a></td>
</tr>
<tr>
<td>Renewal</td>
<td>Do they stay?</td>
<td>Churn, retention</td>
<td><a href="https://up.vocostar.com/charts/churn-rate">Churn rate</a></td>
</tr>
<tr>
<td>After</td>
<td>Is the money real?</td>
<td>Refund rate, LTV</td>
<td><a href="https://up.vocostar.com/charts/refund-rate">Refund rate</a></td>
</tr>
</tbody>
</table></div>

## What is MRR?<a class="h-anchor" href="#what-is-mrr" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-mrr}

MRR is the monthly value of all paid subscriptions at the end of a period. Each subscription's price is normalized to one month: a day counts ×30, a week ×4, two weeks ×2, a month ×1, three months ×⅓, six months ×⅙ and a year ×1/12. Cancelled subscriptions count until they expire, and trials count zero ([charts guide](https://up.vocostar.com/docs/guides/charts)).

**Worked example.** A $9.99 monthly plan adds $9.99. A $59.99 annual plan adds $5.00. A $4.99 weekly plan adds $19.96. Together that is $34.95 of MRR.

- [MRR](https://up.vocostar.com/charts/mrr) is the number itself, and [ARR](https://up.vocostar.com/charts/arr) is MRR times 12.
- [MRR movement](https://up.vocostar.com/charts/mrr-movement) splits the change into new, resubscription, expansion, churned and contraction MRR. The movement equals MRR at the end minus MRR at the start.
- [Revenue](https://up.vocostar.com/charts/revenue) is money received in the period, with gross, net of taxes or proceeds (gross minus the store's commission) as options.

![FullRevenue's MRR Movement chart with demo data](/blog/assets/subscription-app-metrics/mrr-movement.png)

## What is churn?<a class="h-anchor" href="#what-is-churn" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-churn}

Churn is the share of paid subscriptions that ended in a period. FullRevenue divides paid subscriptions that ended in the period by those active when it started. Billing recoveries are subtracted, and the result can be negative or above 100% ([charts guide](https://up.vocostar.com/docs/guides/charts)).

**Worked example.** You start the month with 200 paid subscriptions. 14 end. Monthly churn is 14 ÷ 200 = 7%.

Churn rate depends on plan length. A weekly plan gets a renewal chance every week, and an annual plan once a year, so compare churn within the same plan length. For early churn, [subscription retention](https://up.vocostar.com/charts/subscription-retention) shows what share of each cohort reaches its next paid period.

RevenueCat's 2026 report says over a third of users on annual plans turn off auto-renewal within the first month, and 55% of trial cancellations on 3-day trials happen on Day 0 ([RevenueCat](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)). Our guide to [reducing churn](/blog/reduce-subscription-churn) covers the fixes.

## What is trial conversion?<a class="h-anchor" href="#what-is-trial-conversion" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-trial-conversion}

Trial conversion is the share of trials that become paid subscriptions. FullRevenue's [trial conversion rate](https://up.vocostar.com/charts/trial-conversion-rate) counts customers who started a trial in the period once each, how many converted, and how many are still in the trial. The [trial conversion funnel](https://up.vocostar.com/charts/trial-conversion-funnel) shows where each trial ended: converted, set to convert, set to cancel, billing issue or abandoned.

**Worked example.** 100 customers start a trial in June. 30 converted by the end of July, 10 are still in the trial and 60 did not convert. The rate for finished trials is 30 ÷ 90, or 33%, and 30% if you count all 100.

Adapty reports a global average of 10.9% install-to-trial and 25.6% trial-to-paid, with Health & Fitness highest at 35.0% trial-to-paid ([Adapty](https://adapty.io/state-of-in-app-subscriptions/)). RevenueCat reports a median Day-35 conversion of 10.7% for hard paywalls and 2.1% for freemium apps ([RevenueCat](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)). The vendors define conversion differently, so compare a benchmark only with its own definition.

Related charts: [initial conversion rate](https://up.vocostar.com/charts/initial-conversion-rate), [conversion to paying](https://up.vocostar.com/charts/conversion-to-paying), [trial cancellation rate](https://up.vocostar.com/charts/trial-cancellation-rate), [new trials](https://up.vocostar.com/charts/new-trials), [active trials](https://up.vocostar.com/charts/active-trials) and [active trials movement](https://up.vocostar.com/charts/active-trials-movement).

## What is paywall conversion?<a class="h-anchor" href="#what-is-paywall-conversion" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-paywall-conversion}

Paywall conversion tells you how many people who see your paywall act on it. FullRevenue counts customer and paywall pairs by their first impression. Initial conversions are trials or purchases on calendar days 0 to 3 ([charts guide](https://up.vocostar.com/docs/guides/charts)).

- [Paywall encounter rate](https://up.vocostar.com/charts/paywall-encounter-rate): the share of new customers who saw a paywall.
- [Paywall conversion rate](https://up.vocostar.com/charts/paywall-conversion-rate): the share who then converted.
- [Paywall abandonment rate](https://up.vocostar.com/charts/paywall-abandonment-rate): bounces (no purchase started) against cancelled purchases (a purchase started, none finished).
- [Paywall LTV](https://up.vocostar.com/charts/paywall-ltv): revenue per paywall viewer and per conversion.

This is the number you move with [paywall A/B tests](/blog/paywall-ab-testing-guide).

## What is LTV?<a class="h-anchor" href="#what-is-ltv" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-ltv}

Lifetime value is what a customer pays over their life with the app. Realized LTV counts only money already received. FullRevenue's [realized LTV per customer](https://up.vocostar.com/charts/ltv-per-customer) adds revenue of each period's new customers from day 0 through day N, subtracts refunds in that window and divides by new customers. [Realized LTV per paying customer](https://up.vocostar.com/charts/ltv-per-paying-customer) divides by the paying ones only.

**Worked example.** 1,000 new customers pay $6,000 in their first 90 days, and $500 is refunded in that window. Realized LTV at day 90 is ($6,000 − $500) ÷ 1,000 = $5.50 per customer.

For cohorts too young to show a full year, the [Prediction Explorer](https://up.vocostar.com/charts/ltv-prediction) fills missing months with the chain-ladder method: each month grows by the average growth older cohorts showed between the same two months. Predicted values are flagged. The [Cohort Explorer](https://up.vocostar.com/charts/cohort-explorer) groups customers by first seen, first conversion or first payment and follows revenue, retention or LTV month by month.

## What is refund rate?<a class="h-anchor" href="#what-is-refund-rate" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-refund-rate}

Refund rate is the share of paid transactions that have been refunded. FullRevenue cohorts it by the transaction's date, and counts refunds on the refund date ([charts guide](https://up.vocostar.com/docs/guides/charts)).

- [Refund rate](https://up.vocostar.com/charts/refund-rate) and [refunds](https://up.vocostar.com/charts/refunds) show the share and the money.
- [Refund requests](https://up.vocostar.com/charts/refund-requests) show Apple's refund requests by outcome. See [Apple refund requests and CONSUMPTION_REQUEST](/blog/apple-refund-requests-consumption-info).

## Where are the other charts?<a class="h-anchor" href="#where-are-the-other-charts" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-are-the-other-charts}

The charts index at [up.vocostar.com/charts](https://up.vocostar.com/charts) lists all 43 pages, each with its definition.

- **Revenue and MRR:** [revenue](https://up.vocostar.com/charts/revenue), [ARR](https://up.vocostar.com/charts/arr), [MRR](https://up.vocostar.com/charts/mrr), [MRR movement](https://up.vocostar.com/charts/mrr-movement), [one-time purchases](https://up.vocostar.com/charts/one-time-purchases).
- **Subscriptions:** [active subscriptions](https://up.vocostar.com/charts/active-subscriptions), [active subscriptions movement](https://up.vocostar.com/charts/active-subscriptions-movement), [new paid subscriptions](https://up.vocostar.com/charts/new-paid-subscriptions), [subscription retention](https://up.vocostar.com/charts/subscription-retention), [subscription status](https://up.vocostar.com/charts/subscription-status).
- **Customers:** [new customers](https://up.vocostar.com/charts/new-customers), [active customers](https://up.vocostar.com/charts/active-customers).
- **Conversion:** [initial conversion rate](https://up.vocostar.com/charts/initial-conversion-rate), [conversion to paying](https://up.vocostar.com/charts/conversion-to-paying), [trial conversion funnel](https://up.vocostar.com/charts/trial-conversion-funnel), [trial conversion rate](https://up.vocostar.com/charts/trial-conversion-rate).
- **Trials:** [new trials](https://up.vocostar.com/charts/new-trials), [active trials](https://up.vocostar.com/charts/active-trials), [active trials movement](https://up.vocostar.com/charts/active-trials-movement), [trial cancellation rate](https://up.vocostar.com/charts/trial-cancellation-rate).
- **Paywalls:** [encounter rate](https://up.vocostar.com/charts/paywall-encounter-rate), [conversion rate](https://up.vocostar.com/charts/paywall-conversion-rate), [LTV](https://up.vocostar.com/charts/paywall-ltv), [abandonment rate](https://up.vocostar.com/charts/paywall-abandonment-rate).
- **LTV and cohorts:** [cohort explorer](https://up.vocostar.com/charts/cohort-explorer), [realized LTV per customer](https://up.vocostar.com/charts/ltv-per-customer), [per paying customer](https://up.vocostar.com/charts/ltv-per-paying-customer), [LTV prediction](https://up.vocostar.com/charts/ltv-prediction).
- **Churn and refunds:** [churn rate](https://up.vocostar.com/charts/churn-rate), [refund rate](https://up.vocostar.com/charts/refund-rate), [refunds](https://up.vocostar.com/charts/refunds), [refund requests](https://up.vocostar.com/charts/refund-requests).
- **Why customers leave:** [Google Play cancel reasons](https://up.vocostar.com/charts/google-play-cancel-reasons), [Customer Center survey responses](https://up.vocostar.com/charts/customer-center-survey-responses), [App Store save outcomes](https://up.vocostar.com/charts/app-store-save-outcomes).
- **Ads:** [ad revenue](https://up.vocostar.com/charts/ad-revenue), [eCPM](https://up.vocostar.com/charts/ad-ecpm), [impressions](https://up.vocostar.com/charts/ad-impressions), [fill rate](https://up.vocostar.com/charts/ad-fill-rate), [monetized customers](https://up.vocostar.com/charts/ad-monetized-customers), [clicks](https://up.vocostar.com/charts/ad-clicks), [CTR](https://up.vocostar.com/charts/ad-ctr), [ARPDAU](https://up.vocostar.com/charts/ad-arpdau).

## How does FullRevenue calculate them?<a class="h-anchor" href="#how-does-fullrevenue-calculate-them" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-fullrevenue-calculate-them}

The same rules apply to every chart ([charts guide](https://up.vocostar.com/docs/guides/charts)):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Rule</th>
<th>What it means for you</th>
</tr>
</thead>
<tbody>
<tr>
<td>Sandbox purchases are excluded</td>
<td>A switch shows sandbox data on its own</td>
</tr>
<tr>
<td>Money is in USD at the purchase-date rate</td>
<td>You can switch the display currency (14 are available)</td>
</tr>
<tr>
<td>Periods are UTC</td>
<td>Days start at 00:00 UTC, weeks on Monday</td>
</tr>
<tr>
<td>Stock numbers are end-of-period snapshots</td>
<td>MRR, ARR, actives and trials are counted at the period's end</td>
</tr>
<tr>
<td>Refunds count on the refund date</td>
<td>A refund lowers the month it happened in</td>
</tr>
<tr>
<td>A resubscription is a new subscription</td>
<td>A returning customer starts a new one</td>
</tr>
</tbody>
</table></div>

You can filter and segment by app, store, product, offering, country, platform and app version, compare to the previous period, save a chart with its view and read the same numbers from the API. Known gaps: no tax data, no attribution dimension and no custom-attribute dimension yet, and charts are computed per request ([charts guide](https://up.vocostar.com/docs/guides/charts)). The [subscription revenue calculator](https://up.vocostar.com/tools/subscription-revenue-calculator) lets you model MRR before you have data.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. Create a free project and connect your app ([quickstart](https://up.vocostar.com/docs/getting-started/quickstart)).
2. Open **Analytics > Charts** and save the six charts above to a saved view.
3. Set a weekly habit: MRR, churn, trial conversion, paywall conversion, LTV and refund rate.
4. Segment by store and product when one moves, then drill into the cohort chart.
5. Read the charts from the [API](https://up.vocostar.com/docs/guides/charts) if you want them in your own report.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. The [feature page for charts](https://up.vocostar.com/features/charts) lists everything included.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is MRR in a subscription app?<a class="h-anchor" href="#what-is-mrr-in-a-subscription-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-mrr-in-a-subscription-app}

MRR is the monthly price of every paid subscription added up at the end of a period. Yearly prices are divided by 12, weekly prices multiplied by 4, and trials count zero. A $59.99 annual plan adds $5.00.

### How do you calculate churn?<a class="h-anchor" href="#how-do-you-calculate-churn" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-calculate-churn}

Divide the paid subscriptions that ended in the period by those active when it started. 14 ended out of 200 is 7%. Compare churn within one plan length, since weekly and annual plans renew at different rhythms.

### What is a good trial conversion rate?<a class="h-anchor" href="#what-is-a-good-trial-conversion-rate" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-a-good-trial-conversion-rate}

It depends on the definition. Adapty reports a 25.6% global average trial-to-paid rate, with Health & Fitness at 35.0%. RevenueCat reports a 10.7% median Day-35 conversion for hard paywalls. Track your own trend.

### What is realized LTV?<a class="h-anchor" href="#what-is-realized-ltv" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-realized-ltv}

Realized LTV is the money a cohort has actually paid by a given day, minus refunds, divided by the number of customers. It excludes predictions, which a separate chart provides.

### Which metrics should I watch every week?<a class="h-anchor" href="#which-metrics-should-i-watch-every-week" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-metrics-should-i-watch-every-week}

MRR, churn, trial conversion, paywall conversion, realized LTV and refund rate. If one moves, segment it by store, product and country to find the cause.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
