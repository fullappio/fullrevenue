+++
title = "RevenueCat pricing in 2026, explained (and how to pay less)"
description = "RevenueCat is free to $2,500 a month, then 1% of all tracked revenue, before store fees. See the bill at $5K to $1M and three ways to pay less."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "revenuecat-pricing-explained"
path = "/blog/revenuecat-pricing-explained"
active_nav = "/blog"
og_type = "article"
image = "og/blog/revenuecat-pricing-explained.png"
image_width = 1200
image_height = 630
image_alt = "RevenueCat pricing in 2026, explained (and how to pay less)"
modified = "2026-11-23"
+++


# RevenueCat pricing in 2026, explained (and how to pay less) {#revenuecat-pricing-in-2026-explained-and-how-to-pay-less}

RevenueCat is free until your app tracks $2,500 in a month. After that it charges 1% of **all** your monthly tracked revenue, not only the part above $2,500, and it measures that revenue before Apple, Google and tax take their share. At $50,000 of tracked revenue a month the bill is $500, or $6,000 a year. You can pay less by negotiating or by moving to FullRevenue Cloud, whose Pro plan costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month.

![Bar chart of the monthly cost at four revenue levels: RevenueCat at 1 percent of all tracked revenue against the FullRevenue Cloud price capped at 999 dollars](/blog/assets/revenuecat-pricing-explained/cover.svg)

We checked RevenueCat's pricing page, its documentation and its community forum on October 1, 2026. Every claim about RevenueCat below links to the page it came from.

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Free tier:** RevenueCat's [pricing page](https://www.revenuecat.com/pricing) says you pay nothing up to $2,500 in monthly tracked revenue.
- **Paid tier:** the same page says you then pay 1% of what you track once you reach $2,500 in MTR. MTR means monthly tracked revenue.
- **The 1% applies to everything.** RevenueCat's [account management docs](https://www.revenuecat.com/docs/welcome/set-up-revenuecat/account-management) say the service stays free until MTR reaches $2,500, and that above that limit everyone on the Pro plan is billed 1% of MTR. Their example: $2,600 in MTR in the previous billing cycle means a $26 charge.
- **The base is gross.** The same page says MTR is measured before store commission and taxes.
- **Large apps can negotiate.** The pricing page lists an Enterprise plan with "Custom Pricing & Usage" for apps with high transaction volume.

## How RevenueCat calculates the bill<a class="h-anchor" href="#how-revenuecat-calculates-the-bill" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-revenuecat-calculates-the-bill}

Three details decide your invoice.

### The 1% covers the whole amount<a class="h-anchor" href="#the-1-covers-the-whole-amount" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-1-covers-the-whole-amount}

Many developers read "1% above $2,500" and expect to pay 1% of the excess. That is not how RevenueCat bills. In a November 2023 [community thread](https://community.revenuecat.com/general-questions-7/questions-about-pro-plan-payments-3618), a developer asked whether an app with $3,000 of monthly revenue pays $5 (1% of the $500 over the line) or $30 (1% of the full $3,000). A RevenueCat staff member answered that RevenueCat will not charge until you hit $2,500 in MTR, but that the price is still 1% of the whole amount. The docs example agrees: $2,600 gives $26, not $1.

![Line chart of RevenueCat's monthly bill against tracked revenue: zero until 2,500 dollars, a jump to 25 dollars at 2,500 dollars, then 1 percent of the whole amount, with a dashed line showing the mistaken reading that only the excess is charged](/blog/assets/revenuecat-pricing-explained/step-chart.svg)

So the bill has a step in it. At $2,499 you pay nothing. At $2,600 you pay $26.

### MTR is not MRR<a class="h-anchor" href="#mtr-is-not-mrr" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#mtr-is-not-mrr}

RevenueCat's docs say MTR is not the same as monthly recurring revenue (MRR): it counts all purchases and renewals, including non-subscription products. A one-time $49.99 lifetime purchase counts. So does a consumable pack. If you sell both subscriptions and one-time products, your MTR is higher than your MRR.

### The billing period is not the calendar month<a class="h-anchor" href="#the-billing-period-is-not-the-calendar-month" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-billing-period-is-not-the-calendar-month}

The docs say billing periods are not calendar months. They run from a date in one month to the same date in the next, for example July 15 to August 15. RevenueCat emails an invoice to the project owner at the end of the period.

## The bill at $5K, $10K, $50K, $250K and $1M<a class="h-anchor" href="#the-bill-at-5k-10k-50k-250k-and-1m" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-bill-at-5k-10k-50k-250k-and-1m}

This table uses RevenueCat's published rule (1% of all MTR once MTR is above $2,500) and the FullRevenue Cloud prices from our [pricing page](https://up.vocostar.com/pricing).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Monthly tracked revenue</th>
<th>RevenueCat</th>
<th>FullRevenue Cloud Pro</th>
</tr>
</thead>
<tbody>
<tr>
<td>$5,000</td>
<td>$50</td>
<td>$0</td>
</tr>
<tr>
<td>$10,000</td>
<td>$100</td>
<td>$0</td>
</tr>
<tr>
<td>$50,000</td>
<td>$500</td>
<td>$200</td>
</tr>
<tr>
<td>$250,000</td>
<td>$2,500</td>
<td>$999 (capped)</td>
</tr>
<tr>
<td>$1,000,000</td>
<td>$10,000</td>
<td>$999 (capped)</td>
</tr>
</tbody>
</table></div>

Two notes on the FullRevenue column:

- **Pro is one plan with one rate.** It costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. The rate never rises. See [Cloud billing](https://up.vocostar.com/docs/guides/cloud-billing).
- **Building and testing are free, no card needed.** Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.

Over a year, the gap at $50,000 a month is $6,000 for RevenueCat against $2,400 for FullRevenue Cloud. At $1,000,000 a month it is $120,000 against $11,988.

## Gross versus net: what 1% really costs you<a class="h-anchor" href="#gross-versus-net-what-1-really-costs-you" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#gross-versus-net-what-1-really-costs-you}

Apple and Google take their commission first, and RevenueCat's 1% is calculated on the amount before that. The percentage of what you actually keep is therefore higher than 1%.

![Two stacked bars for 10,000 dollars of customer charges: Apple takes 30 or 15 percent, RevenueCat's fee is 100 dollars on the gross amount, and the developer keeps the rest](/blog/assets/revenuecat-pricing-explained/gross-vs-net.svg)

Take $10,000 charged to customers in a month:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Store commission</th>
<th>Apple takes</th>
<th>You receive from Apple</th>
<th>RevenueCat fee (1% of $10,000)</th>
<th>Fee as a share of what you receive</th>
</tr>
</thead>
<tbody>
<tr>
<td>30%</td>
<td>$3,000</td>
<td>$7,000</td>
<td>$100</td>
<td>1.43%</td>
</tr>
<tr>
<td>15%</td>
<td>$1,500</td>
<td>$8,500</td>
<td>$100</td>
<td>1.18%</td>
</tr>
</tbody>
</table></div>

Apple's rate is 15% for apps in the [Small Business Program](https://developer.apple.com/app-store/small-business-program/) (up to $1 million in proceeds in the prior calendar year) and for subscribers who have paid for more than a year. Otherwise a subscriber's first year is at 30%, per Apple's [subscriptions page](https://developer.apple.com/app-store/subscriptions/). Taxes are collected on top of the price in many countries, and RevenueCat's base includes them, which pushes the fee slightly higher still.

## Three ways to pay less<a class="h-anchor" href="#three-ways-to-pay-less" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#three-ways-to-pay-less}

### 1. Stay and plan for it<a class="h-anchor" href="#1-stay-and-plan-for-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-stay-and-plan-for-it}

RevenueCat is the older and larger product. It lists [SOC 2 Type II](https://www.revenuecat.com/security-and-compliance) controls audited each year by an independent CPA firm, and it has years of production use behind its SDKs. If you are small, $26 or $100 a month is cheap for a service that works. Staying is a fair choice. Do the sum once a year so the bill never surprises you.

### 2. Negotiate<a class="h-anchor" href="#2-negotiate" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-negotiate}

The pricing page says the Enterprise plan has custom pricing and usage terms for apps with high volume, and it names volume discounts among the benefits. If you track $250,000 a month or more, that is a $2,500 monthly bill, so a conversation costs you nothing. Ask for a rate or a cap in writing. We do not know what RevenueCat offers, so treat any number here as a question to ask, not a promise.

### 3. Move to FullRevenue Cloud<a class="h-anchor" href="#3-move-to-fullrevenue-cloud" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-move-to-fullrevenue-cloud}

FullRevenue is an open-source backend that speaks the same API as RevenueCat's. You keep the RevenueCat SDK in your app and change one setting, the proxy URL, to `https://up.vocostar.com`. Your offerings, entitlements and purchase code stay as they are. See [Connect your app](https://up.vocostar.com/docs/getting-started/connect-your-app) for the exact call in each SDK.

FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month. Above that it costs 0.5% of the revenue above $10,000, never more than $999 a month.

Be clear about what you give up. FullRevenue launched in 2026, so it has far less production history than RevenueCat. You can keep the RevenueCat SDK in proxy mode, or swap in the FullRevenue SDK, which is published for every platform (2026-10-02) and keeps the same imports ([SDK guides](https://up.vocostar.com/docs/sdks)). Test in sandbox before you ship. The [migration guide](https://up.vocostar.com/blog/migrating-from-revenuecat-without-data-loss) shows how to run both systems side by side so that a customer never loses access.

## How to choose<a class="h-anchor" href="#how-to-choose" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-to-choose}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Your situation</th>
<th>Likely best option</th>
</tr>
</thead>
<tbody>
<tr>
<td>Under $2,500 a month</td>
<td>Stay. RevenueCat is free.</td>
</tr>
<tr>
<td>$2,500 to $10,000 a month</td>
<td>Stay, or try FullRevenue Cloud Pro, which costs $0 at this size.</td>
</tr>
<tr>
<td>$10,000 to $50,000 a month</td>
<td>Compare the Cloud price with your bill. Run a test project first.</td>
</tr>
<tr>
<td>Above $50,000 a month</td>
<td>Ask RevenueCat for Enterprise terms and test FullRevenue Cloud in parallel.</td>
</tr>
</tbody>
</table></div>

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. [Create an account](https://up.vocostar.com/signup) and a project. Building and testing are free, no card needed.
2. Add your App Store or Google Play app and its store credentials. The guides for [App Store](https://up.vocostar.com/docs/guides/app-store) and [Google Play](https://up.vocostar.com/docs/guides/google-play) list each step.
3. Import your RevenueCat catalog and customers with the [importer](https://up.vocostar.com/docs/migrate/importer). It runs on your machine.
4. In a test build, set the SDK's proxy URL to `https://up.vocostar.com` and make a sandbox purchase.
5. Run both systems side by side with the [dual-run guide](https://up.vocostar.com/docs/migrate/dual-run), then switch with an app update.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### How much does RevenueCat cost per month?<a class="h-anchor" href="#how-much-does-revenuecat-cost-per-month" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-much-does-revenuecat-cost-per-month}

RevenueCat is free up to $2,500 in monthly tracked revenue. Above that it charges 1% of all tracked revenue ([RevenueCat pricing](https://www.revenuecat.com/pricing)). That is $50 at $5,000, $500 at $50,000 and $10,000 at $1,000,000.

### Does RevenueCat charge 1% of all revenue or only the part above $2,500?<a class="h-anchor" href="#does-revenuecat-charge-1-of-all-revenue-or-only-the-part-above-2500" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-revenuecat-charge-1-of-all-revenue-or-only-the-part-above-2500}

All of it. RevenueCat's [docs](https://www.revenuecat.com/docs/welcome/set-up-revenuecat/account-management) give $2,600 of MTR as a $26 charge, and a RevenueCat staff member confirmed the same reading in a [community thread](https://community.revenuecat.com/general-questions-7/questions-about-pro-plan-payments-3618).

### Is RevenueCat's fee calculated before or after Apple's commission?<a class="h-anchor" href="#is-revenuecats-fee-calculated-before-or-after-apples-commission" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#is-revenuecats-fee-calculated-before-or-after-apples-commission}

Before. The docs say MTR is measured before store commission and taxes. At a 30% store commission, a 1% fee on gross is about 1.43% of what you receive.

### What is the cheapest alternative to RevenueCat?<a class="h-anchor" href="#what-is-the-cheapest-alternative-to-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-cheapest-alternative-to-revenuecat}

FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month, and it keeps the RevenueCat SDK in your app. [Start for free](https://up.vocostar.com/signup).

### Can I negotiate RevenueCat's price?<a class="h-anchor" href="#can-i-negotiate-revenuecats-price" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-negotiate-revenuecats-price}

RevenueCat's pricing page lists an Enterprise plan with custom pricing for high-volume apps. Contact them with your tracked revenue and ask for terms in writing.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
