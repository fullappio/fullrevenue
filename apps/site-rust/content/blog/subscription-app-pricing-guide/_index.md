+++
title = "How to price a subscription app in 2026: plans, trials, regions"
description = "Price a subscription app with data: median prices, plans, trial length, regional pricing, price increase consent on both stores, and how to test prices."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "subscription-app-pricing-guide"
path = "/blog/subscription-app-pricing-guide"
active_nav = "/blog"
og_type = "article"
image = "og/blog/subscription-app-pricing-guide.png"
image_width = 1200
image_height = 630
image_alt = "How to price a subscription app in 2026: plans, trials, regions"
modified = "2026-11-23"
+++


# How to price a subscription app in 2026: plans, trials, regions {#how-to-price-a-subscription-app-in-2026-plans-trials-regions}

Start with the market's medians, then test structure before price. Adapty's 2026 report puts global median prices at $7.48 a week, $12.99 a month and $38.42 a year. Its experiment data ranks tests of locale, trial, plan duration and plan count above tests of the price itself. So the order is: pick two or three plans, set a trial, price each country, and only then tune the number.

This guide covers each step, the consent rules that apply when you raise a price on the App Store and Google Play, and how to run price tests without an app release. All numbers link their source and were checked in October 2026. They are medians across many apps, so use them as a starting line and not as an answer.

![Horizontal bars of lifetime value uplift by experiment type in Adapty's data: locale 62.3 percent, trial 59.6, plan duration 58.7, plan count 57.1, price 45.5](/blog/assets/subscription-app-pricing-guide/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Median prices (2025 data):** $7.48 weekly, $12.99 monthly, $38.42 yearly ([Adapty](https://adapty.io/state-of-in-app-subscriptions/)).
- **Plans:** weekly plans earned 55.5% of subscription revenue, monthly 11.7% and annual 22.5% ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)). Health and fitness is the exception, where annual earns 60.6%.
- **Trials:** trials of 17 to 32 days convert at a median of 42.5%, against 25.5% for trials under 4 days, yet 46.5% of apps use the short ones ([RevenueCat](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)).
- **Regions:** European apps charge 29% to 39% more than North American ones, and one global price likely under-charges Europe ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)).
- **Price increases:** Apple asks for consent only in some cases. Google Play defaults to opt-in. Both stores expire the subscription if a customer who must consent does not.
- **Testing:** run offering experiments, compare revenue per new customer, and wait for at least 100 customers in each variant.

## What do subscription apps charge in 2026?<a class="h-anchor" href="#what-do-subscription-apps-charge-in-2026" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-do-subscription-apps-charge-in-2026}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Plan</th>
<th>Median price</th>
<th>Share of subscription revenue</th>
</tr>
</thead>
<tbody>
<tr>
<td>Weekly</td>
<td>$7.48</td>
<td>55.5%</td>
</tr>
<tr>
<td>Monthly</td>
<td>$12.99</td>
<td>11.7%</td>
</tr>
<tr>
<td>Annual</td>
<td>$38.42</td>
<td>22.5%</td>
</tr>
</tbody>
</table></div>

Source: [Adapty, State of In-App Subscriptions 2026](https://adapty.io/state-of-in-app-subscriptions/) and the [report summary](https://adapty.io/blog/mobile-app-monetization-2026/). The shares are for 2025.

Weekly plans start trials at up to 5.4 times the rate of annual plans. Adapty reports 9.8% install-to-trial conversion for weekly plans and 1.8% for annual, in the upper-mid price tier. The weekly-with-trial group is worth $54.50 per user by day 380, from $7.40 at day 0 ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)). Our [weekly vs annual post](/blog/weekly-vs-annual-subscriptions) has the detail. Apple's rule applies when you show several plans: the amount billed must be the most prominent price, and a per-week breakdown must be smaller ([Apple](https://developer.apple.com/app-store/subscriptions/)).

## How many plans should I offer?<a class="h-anchor" href="#how-many-plans-should-i-offer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-many-plans-should-i-offer}

Two or three. Adapty's data puts plan-count tests at a 57.1% lifetime value uplift, close to plan-duration tests at 58.7%. A common starting set is annual, which many apps pre-select, plus either weekly or monthly. Monthly is the weakest top of funnel in Adapty's data, at 0.3% install-to-trial, so check whether you need it.

Annual plans have one trap. RevenueCat found that the first month accounts for 35% of all annual cancellations, as customers switch off auto-renew early ([RevenueCat](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)). Price the annual plan as a first purchase that must earn the second one.

On the App Store, put weekly, monthly and annual products in one subscription group so customers can move between them ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/offer-auto-renewable-subscriptions)). See [upgrades and downgrades](/blog/subscription-upgrades-downgrades). On Google Play, make them base plans of one subscription ([base plans guide](/blog/google-play-base-plans-and-offers)).

## Should I offer a free trial, and how long?<a class="h-anchor" href="#should-i-offer-a-free-trial-and-how-long" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-offer-a-free-trial-and-how-long}

Test it. RevenueCat's 2026 data shows three things:

- **Longer trials convert better.** 17 to 32 day trials convert 70% better than trials under 4 days, 42.5% against 25.5%.
- **Short trials end fast.** 55.4% of 3-day trial cancellations happen on day 0, and 84% happen by day 1.
- **Most apps still use short trials.** The share of trials under 4 days rose from 42.1% to 46.5%.

All three are from the [RevenueCat report](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026). Adapty adds that 89.4% of trial starts happen on install day, so your first paywall carries almost all of your trial starts. It also finds that trials do not help everywhere. The trial's lifetime value premium over direct buyers is +85.1% in Utilities and -21.2% in Lifestyle ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)).

Platform rules to design around:

- **Apple.** Customers can redeem one introductory offer per subscription group. A free-trial purchase flow must clearly show how long the trial lasts and the price billed after it ([Apple](https://developer.apple.com/app-store/subscriptions/)). See [Apple's free trial toggle rejection](/blog/apple-free-trial-toggle-rejection).
- **Google Play.** A free trial is an offer phase that can last from 3 days to 3 years ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

## How do I set prices by country?<a class="h-anchor" href="#how-do-i-set-prices-by-country" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-set-prices-by-country}

Both stores price per country, and both convert for you.

- **App Store.** Price each subscription per storefront from 800 price points, with 100 more on request. App Store Connect suggests comparable prices for all 175 countries and regions, taking taxes and exchange rates into account, and you can change any of them ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/manage-pricing-for-auto-renewable-subscriptions)).
- **Google Play.** Enter a tax-exclusive price. Play converts it to each currency, adds tax where prices include it, and rounds to local price endings. You can also set one country by hand ([Google](https://support.google.com/googleplay/android-developer/answer/140504)).

Why bother? Adapty finds locale tests, which cover translation and currency, give the highest lifetime value uplift of any experiment type, at 62.3%. It also finds European monthly prices at $15.25 against $10.95 in North America. Its advice is that one global price likely under-charges Europe and may over-charge markets with lower purchasing power, such as Latin America ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)). Start with your top five revenue countries and set their prices by hand.

Prices are one half of the work. Apple's net revenue is 70% of the price in a subscriber's first year and 85% after a year of paid service, or 85% from day one for Small Business Program members, before taxes ([Apple](https://developer.apple.com/app-store/subscriptions/)). Google changed its service fees by region in 2026, so read its [fee page](https://support.google.com/googleplay/android-developer/answer/112622) before you model margins.

## How do price increases work on each store?<a class="h-anchor" href="#how-do-price-increases-work-on-each-store" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-price-increases-work-on-each-store}

![Two panels: Apple asks for consent only if the region requires it, the increase is over 50 percent and over about 5 dollars, or the subscriber had a rise in the last 12 months. Google Play defaults to opt-in and allows opt-out only in some countries, once a year per base plan](/blog/assets/subscription-app-pricing-guide/price-increase-rules.svg)

**Price decreases** are automatic on both stores. Existing subscribers renew at the lower price. On Apple you cannot keep the higher price for them ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/manage-pricing-for-auto-renewable-subscriptions)).

**Apple.** You can schedule one price change at a time per storefront. A raise needs subscriber consent when any of these is true: the region requires consent for any change, the raise is more than 50% and more than about US$5 per period (US$50 for annual plans), or the subscriber already had a raise in the past 12 months. Otherwise Apple sends notices only. Apple asks consent about 60 days ahead for plans of two months or longer, 27 days for monthly and 7 days for weekly. A subscriber who does not agree is expired at the end of the current cycle. You can keep any number of active subscribers at their old price ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/manage-pricing-for-auto-renewable-subscriptions), [Apple](https://developer.apple.com/app-store/subscriptions/)). If you have several price cohorts, raise the one closest to the current price first so nobody sees two raises.

**Google Play.** Changing a base plan's price puts current payers in a legacy price cohort. A raise is opt-in or opt-out ([Google](https://support.google.com/googleplay/android-developer/answer/12154973)):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Opt-in</th>
<th>Opt-out</th>
</tr>
</thead>
<tbody>
<tr>
<td>Customer action</td>
<td>Must agree, or the subscription is canceled before the first higher charge</td>
<td>Can cancel, otherwise pays the new price</td>
</tr>
<tr>
<td>Notice</td>
<td>At least 30 days</td>
<td>At least 30 or 60 days, by country</td>
</tr>
<tr>
<td>Where</td>
<td>Any country</td>
<td>Only some countries, for developers in good standing</td>
</tr>
<tr>
<td>Limits</td>
<td>None stated</td>
<td>One per base plan and country in 365 days. The raise may not exceed the greater of 50% or 17 US cents a day</td>
</tr>
<tr>
<td>You must</td>
<td>Nothing extra</td>
<td>Certify your terms reserve the right, and show an in-app notice at least 30 days ahead</td>
</tr>
</tbody>
</table></div>

You can end a legacy cohort to move its users to the current price, and a raise that fails the opt-out criteria becomes opt-in. Play Billing Lab can test a price change for one license tester without touching other subscribers ([Android Developers](https://developer.android.com/google/play/billing/test)).

Warn customers first. Apple's guide suggests an in-app message that explains the value before the consent sheet appears ([Apple](https://developer.apple.com/app-store/subscriptions/)).

## How do I test prices?<a class="h-anchor" href="#how-do-i-test-prices" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-i-test-prices}

Treat each price as a separate store product, because a product has one price per storefront. Put each product in its own offering, and split new customers between the offerings.

1. Create a product for each price in App Store Connect and Play Console, for example `pro_annual_39` and `pro_annual_49`.
2. Add both to FullRevenue and attach them to the same `pro` entitlement.
3. Create two offerings, each with its own paywall. See [targeting and experiments](https://up.vocostar.com/docs/guides/targeting-and-experiments).
4. Open **Experiments**, select **New experiment**, pick the two offerings and the share of customers to enroll, and select **Start**. Customers keep the same variant.
5. Read **Results**: customers, conversions, trials, revenue, revenue per customer and the chance the treatment converts better. Wait for at least 100 customers in each variant.

Judge by revenue per new customer over 30 to 60 days, not trial starts. Experiments compare two offerings at a time, and results show revenue and conversions, so also check refunds in store reports. To price by country, make an audience on the customer's country and a targeting rule that shows a different offering ([docs](https://up.vocostar.com/docs/guides/targeting-and-experiments)).

Adapty reports that apps running experiments earn about 40 times more revenue than apps that do not. That is a correlation, since bigger apps test more, but it shows testing is normal practice ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)).

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

- **Experiments** compare offerings with a deterministic split and a results page ([experiments feature](https://up.vocostar.com/features/experiments)).
- **Targeting** shows a different offering by country, platform or app version.
- **Charts** show the result: [MRR](https://up.vocostar.com/charts/mrr), [trial conversion rate](https://up.vocostar.com/charts/trial-conversion-rate) and [paywall conversion rate](https://up.vocostar.com/charts/paywall-conversion-rate).
- **Price increase events.** FullRevenue sends `PRICE_INCREASE_CONSENT_REQUIRED` and `PRICE_INCREASE_CONSENT_APPROVED` webhooks, so you can message affected customers ([lifecycle reference](https://up.vocostar.com/docs/concepts/subscriptions-and-events)).
- **Model the margin** with the [subscription revenue calculator](https://up.vocostar.com/tools/subscription-revenue-calculator) and the [App Store fee calculator](https://up.vocostar.com/tools/app-store-fee-calculator).

For the App Store and Google Play, prices live in the stores, not in FullRevenue. You change a price in App Store Connect or Play Console, and FullRevenue records what customers actually pay.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is a good price for a subscription app?<a class="h-anchor" href="#what-is-a-good-price-for-a-subscription-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-a-good-price-for-a-subscription-app}

Start near the medians, $7.48 a week, $12.99 a month and $38.42 a year in Adapty's data, then adjust for your category and country ([Adapty](https://adapty.io/state-of-in-app-subscriptions/)). Medians hide big category gaps, so test.

### Should I use weekly, monthly or annual pricing?<a class="h-anchor" href="#should-i-use-weekly-monthly-or-annual-pricing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-i-use-weekly-monthly-or-annual-pricing}

Weekly earned the largest share of subscription revenue in 2025, annual leads in Health and Fitness, and monthly is the weakest at the top of the funnel in Adapty's data. Offer two or three plans and let an experiment pick the default ([weekly vs annual](/blog/weekly-vs-annual-subscriptions)).

### Can I raise prices on existing subscribers without their consent?<a class="h-anchor" href="#can-i-raise-prices-on-existing-subscribers-without-their-consent" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-raise-prices-on-existing-subscribers-without-their-consent}

Sometimes. Apple notifies without asking for consent unless a trigger applies, such as a raise over 50% and about $5. Google allows opt-out raises only in some countries, once per year per base plan ([Apple](https://developer.apple.com/help/app-store-connect/manage-subscriptions/manage-pricing-for-auto-renewable-subscriptions), [Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

### What happens to a subscriber who ignores a price increase?<a class="h-anchor" href="#what-happens-to-a-subscriber-who-ignores-a-price-increase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-to-a-subscriber-who-ignores-a-price-increase}

If consent is required and the subscriber does not respond, Apple expires the subscription at the end of the billing cycle. On Google Play an opt-in raise cancels the subscription before the first charge at the new price ([Apple](https://developer.apple.com/app-store/subscriptions/), [Google](https://support.google.com/googleplay/android-developer/answer/12154973)).

### How long should a price test run?<a class="h-anchor" href="#how-long-should-a-price-test-run" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-long-should-a-price-test-run}

Until each variant has at least 100 customers, and then until the revenue per customer reflects the 30 to 60 days you care about. FullRevenue's results page shows the numbers and the chance the treatment is better ([experiments](https://up.vocostar.com/docs/guides/targeting-and-experiments)).

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
