+++
title = "Paywall best practices for 2026: what the data says | FullRevenue Blog"
description = "The paywall pattern that wins in 2026 is a long quiz, a plan reveal and a hard paywall in two pages with a trial timeline. Here is the data behind each part."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "paywall-best-practices-2026"
path = "/blog/paywall-best-practices-2026"
active_nav = "/blog"
og_type = "article"
image = "og/blog/paywall-best-practices-2026.png"
image_width = 1200
image_height = 630
image_alt = "Paywall best practices for 2026: what the data says | FullRevenue Blog"
modified = "2026-11-23"
+++


# Paywall best practices for 2026: what the data says {#paywall-best-practices-for-2026-what-the-data-says}

The paywall pattern with the strongest 2026 data is a hard paywall at the end of a long, personalized quiz. The paywall opens on value, explains the free trial as a timeline, pre-selects one plan, and shows a second offer when the user closes it. RevenueCat reports that hard paywalls reach a median 10.7% conversion by Day 35, against 2.1% for freemium apps.

This post is the map. Each section gives the data for one decision and links to a deeper post. Every number is the source's own result, with the source linked, checked in October 2026. We do not publish results from FullRevenue customers.

![Five steps of the 2026 pattern: a long quiz, building your plan, plan is ready, a two-page paywall and an exit offer](/blog/assets/paywall-best-practices-2026/cover.svg)

## Key numbers<a class="h-anchor" href="#key-numbers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#key-numbers}

- **10.7% vs 2.1%.** Median Day-35 conversion for hard-paywall apps against freemium apps, and $3.09 vs $0.38 revenue per install at day 60 ([RevenueCat, State of Subscription Apps 2026](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)).
- **89.4% of trial starts happen on install day** ([Adapty, State of In-App Subscriptions 2026](https://adapty.io/blog/mobile-app-monetization-2026/)). RevenueCat's 2025 report puts the share at 82% ([RevenueCat 2025](https://revenuecat.com/state-of-subscription-apps-2025)). Your first session is your trial funnel.
- **12.41% vs 9.07%.** Conversion of multi-page onboarding paywalls against single-page ones, across 40 million paywall opens ([Superwall](https://superwall.com/blog/new-postmulti-page-onboarding-paywalls-convert-37-better-than-single-page-heres-why)).
- **+23% trial conversions and 55% fewer complaints** after Blinkist explained its trial and offered a reminder ([Growth.design](https://growth.design/case-studies/trial-paywall-challenge)).
- **55.5% of subscription revenue comes from weekly plans**, up from 43.3% two years earlier ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)).
- **17% of total revenue** came from discounted offers shown after a cancelled purchase, across 18 companies ([Superwall](https://superwall.com/blog/17-revenue-boost-with-transaction-abandon-paywalls-a-case-study)).

## Should the paywall be hard or soft?<a class="h-anchor" href="#should-the-paywall-be-hard-or-soft" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-the-paywall-be-hard-or-soft}

A hard paywall is the stronger default for apps whose value shows up in the first session. RevenueCat's 2026 data has hard paywalls at $3.09 per install by day 60 against $0.38 for freemium, and one-year retention of yearly subscribers is close to equal (27% against 28%). The cost is a higher refund rate, which RevenueCat's 2025 report put at 5.8% against 3.4%.

Freemium still wins when your growth comes from a free tier that spreads by word of mouth, or when users need weeks to see value. Read the full numbers in [Hard paywall vs freemium](/blog/hard-paywall-vs-freemium).

## How long should the quiz be before the paywall?<a class="h-anchor" href="#how-long-should-the-quiz-be-before-the-paywall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-long-should-the-quiz-be-before-the-paywall}

Ask about ten things, then show the paywall. Lazyweb studied 40 onboarding flows in July 2026: the median paywall appeared at step 11, the average flow had 17.2 steps, and some flows put it at step 31 of 46 ([Lazyweb](https://www.lazyweb.com/research/how-many-steps-before-the-paywall-in-onboarding)). Cal AI, a calorie-tracking app, ran 61 experiments on its onboarding paywall and reports that 57% of paywall viewers start a purchase ([Superwall case study](https://superwall.com/case-studies/cal-ai)).

The order we suggest: questions, an insight screen, a "building your plan" moment, a plan summary, then the paywall. Lazyweb found a generic screen right before the paywall in 28 of 40 flows, and recommends a value recap or plan reveal there instead. The steps are in [The onboarding quiz before a hard paywall](/blog/onboarding-quiz-before-paywall).

## What belongs on the paywall?<a class="h-anchor" href="#what-belongs-on-the-paywall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-belongs-on-the-paywall}

![Phone wireframe with nine numbered parts of a paywall, from the close button to the exit drawer](/blog/assets/paywall-best-practices-2026/wireframe.svg)

Top to bottom:

1. A small, low-contrast X at the top left and Restore at the top right. Apple requires a way to restore purchases on the sign-up screen ([Apple, subscriptions](https://developer.apple.com/app-store/subscriptions/)).
2. A headline built from the user's answers.
3. Three to five benefit lines.
4. The trial timeline: today, a reminder, the charge date.
5. Social proof that is real: a rating, a user count, one review.
6. Two plan cards with one pre-selected and a savings badge.
7. A full-width button with a plain label.
8. One disclosure line with the trial length and the price after it, then Terms and Privacy.
9. An exit drawer when the user taps X.

Plain beats busy. In a Superwall test, a stripped-down paywall (an image, a headline and a button) beat a feature-comparison chart by 111% ([Superwall](https://superwall.dev/blog/the-paywall-tactics-behind-usd100k-month-apps)). In the same article, plain plan names plus "No commitment, cancel anytime" under the button added 10%.

## Which changes moved the numbers most?<a class="h-anchor" href="#which-changes-moved-the-numbers-most" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#which-changes-moved-the-numbers-most}

![Horizontal bars showing six paywall changes and the lift each source reports](/blog/assets/paywall-best-practices-2026/lifts.svg)

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Change</th>
<th>Reported result</th>
<th>Source</th>
</tr>
</thead>
<tbody>
<tr>
<td>Simple paywall instead of a comparison chart</td>
<td>+111%</td>
<td><a href="https://superwall.dev/blog/the-paywall-tactics-behind-usd100k-month-apps">Superwall</a></td>
</tr>
<tr>
<td>Reviews, a strong statistic and price anchoring</td>
<td>+72% install-to-trial</td>
<td><a href="https://www.revenuecat.com/blog/growth/paywall-redesigns-case-studies/">RevenueCat case studies</a></td>
</tr>
<tr>
<td>Timeline paywall (Pepper)</td>
<td>+50% lifetime value</td>
<td><a href="https://superwall.com/case-studies/pepper">Superwall</a></td>
</tr>
<tr>
<td>Two or more pages instead of one</td>
<td>12.41% vs 9.07% conversion</td>
<td><a href="https://superwall.com/blog/new-postmulti-page-onboarding-paywalls-convert-37-better-than-single-page-heres-why">Superwall</a></td>
</tr>
<tr>
<td>Trial transparency and a reminder offer (Blinkist)</td>
<td>+23% trial conversions</td>
<td><a href="https://growth.design/case-studies/trial-paywall-challenge">Growth.design</a></td>
</tr>
<tr>
<td>Real reviews plus weekly price anchoring</td>
<td>+17% revenue per user</td>
<td><a href="https://www.revenuecat.com/blog/growth/paywall-redesigns-case-studies/">RevenueCat case studies</a></td>
</tr>
</tbody>
</table></div>

Two cautions. The metrics differ by row, so compare within a row only. And the RevenueCat redesigns also added a trial toggle, which Apple now rejects (next section).

## What does Apple reject in 2026?<a class="h-anchor" href="#what-does-apple-reject-in-2026" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-does-apple-reject-in-2026}

Two common 2025 tactics now cause App Review problems:

- **The free-trial toggle.** Since mid-January 2026, apps with a switch that adds or removes the trial have been rejected under guideline 3.1.2 ([RevenueCat](https://www.revenuecat.com/blog/growth/rip-toggle-paywall)). Ship a separate plan card with the trial instead. See [Apple's free-trial toggle rejection](/blog/apple-free-trial-toggle-rejection).
- **A rating prompt in onboarding.** RevenueCat reports Apple citing guideline 5.6.3 for this ([RevenueCat](https://www.revenuecat.com/blog/engineering/dont-prompt-ratings-during-onboarding)). Guideline 5.6.1 says to use Apple's own review prompt and disallows custom review prompts ([Apple](https://developer.apple.com/app-store/review/guidelines/)). Ask after the user finishes something.

Apple also requires that the billed amount be the most prominent price on the purchase screen, with any per-week breakdown smaller and below it ([Apple, subscriptions](https://developer.apple.com/app-store/subscriptions/)).

## How should you show the free trial?<a class="h-anchor" href="#how-should-you-show-the-free-trial" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-should-you-show-the-free-trial}

As a timeline with dates. Blinkist's variant addressed the fear of forgetting to cancel, and push-reminder opt-in went from 6% to 74% ([Growth.design](https://growth.design/case-studies/trial-paywall-challenge)). Pepper's timeline paywall raised lifetime value by 50% and outperformed every other paywall the team tested. Build instructions are in [Free trial timeline paywall](/blog/free-trial-timeline-paywall).

## Weekly, monthly or annual?<a class="h-anchor" href="#weekly-monthly-or-annual" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#weekly-monthly-or-annual}

Show at least two plans and pre-select one. Weekly plans now earn 55.5% of subscription revenue, and install-to-trial conversion is 9.8% for weekly plans against 1.8% for annual ([Adapty](https://adapty.io/blog/mobile-app-monetization-2026/)). Health & Fitness is the exception, where annual plans earn 60.6% of revenue. Superwall's example is an app where 37% of buyers picked yearly: switching the default to annual could lift that to 63% ([Superwall newsletter](https://superwall.dev/blog/the-superwall-newsletter-volume-1)). See [Weekly vs annual subscriptions](/blog/weekly-vs-annual-subscriptions).

## One page or several?<a class="h-anchor" href="#one-page-or-several" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#one-page-or-several}

Several. Superwall's 2026 sample compared 40 million onboarding paywall opens from February to May 2026 and found 12.41% conversion for multi-page flows against 9.07% for single pages. Multi-page flows were only 24% of the sample, and the comparison is across apps rather than one randomized test, so test it on your own traffic. Layouts are in [Multi-page paywalls](/blog/multi-page-paywalls).

## What happens when the user leaves?<a class="h-anchor" href="#what-happens-when-the-user-leaves" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-when-the-user-leaves}

Show a second offer once. Superwall's study of transaction-abandon offers had a 3.3% refund rate in the offer group and 6.8% in the control group. Superwall also notes that such offers can draw App Review scrutiny, so name the real price and period. See [Paywall exit offers](/blog/paywall-exit-offers).

## How do you know a change worked?<a class="h-anchor" href="#how-do-you-know-a-change-worked" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-know-a-change-worked}

Test it. Adapty reports that apps running 50 or more experiments earn 18.7 times the median revenue of single-experiment apps, and that trial setup and plan-length changes show larger lifetime value uplifts (59.6% and 58.7%) than price changes (45.5%) ([Adapty](https://adapty.io/state-of-in-app-subscriptions/)). That is a correlation across apps, but the direction is clear: change structure before price.

## How to do this with FullRevenue<a class="h-anchor" href="#how-to-do-this-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-to-do-this-with-fullrevenue}

1. Open **Paywalls** and pick a template from the gallery: Trial timeline, Annual first, Story pages, Reviews, Limited offer or Web checkout. Choose the offering, add your app name, accent color and Terms and Privacy links. See the [paywalls guide](https://up.vocostar.com/docs/guides/paywalls) and the [paywalls feature page](https://up.vocostar.com/features/paywalls).
2. Edit it in the visual editor, or describe the app and let the AI generator draft it.
3. Show it with `PaywallView()` (iOS) or the matching call on Android, React Native and Flutter. Publishing changes the paywall without an app release.
4. Build a second paywall and run an A/B test between two offerings. Results show customers per variant, conversions, revenue per customer and the chance the treatment converts better. See [targeting and experiments](https://up.vocostar.com/docs/guides/targeting-and-experiments) and the [experiments feature page](https://up.vocostar.com/features/experiments).
5. For a quiz that runs on the web before the app, use [funnels](https://up.vocostar.com/docs/guides/funnels) ([funnels feature page](https://up.vocostar.com/features/funnels)). Answers become customer attributes.
6. Track the result on the [paywall conversion chart](https://up.vocostar.com/charts/paywall-conversion-rate) and the [trial conversion rate chart](https://up.vocostar.com/charts/trial-conversion-rate).

![The FullRevenue paywall template gallery with Trial timeline, Annual first, Feature hero and Free vs Pro](/blog/assets/paywall-best-practices-2026/paywalls-gallery.png)

The open-source [Focus sample app](https://github.com/fullappio/fullrevenue) follows this pattern end to end: an onboarding quiz, a "building your plan" screen, a two-page paywall with a trial timeline, annual pre-selected, and an exit offer. RevenueCat's paywall builder is more mature, and it has an exit-offer editor that FullRevenue does not have yet.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is the best paywall type in 2026?<a class="h-anchor" href="#what-is-the-best-paywall-type-in-2026" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-the-best-paywall-type-in-2026}

A hard paywall after a long personalized quiz, with a trial timeline and two or more plans. RevenueCat's 2026 data has hard-paywall apps at a 10.7% median Day-35 conversion against 2.1% for freemium. Freemium suits apps that grow through a free tier.

### How many steps should onboarding have before the paywall?<a class="h-anchor" href="#how-many-steps-should-onboarding-have-before-the-paywall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-many-steps-should-onboarding-have-before-the-paywall}

About ten to fifteen. The median paywall in Lazyweb's July 2026 sample of 40 flows sat at step 11 of an average 17.2 steps. Keep one question per screen and show progress.

### Should the paywall have a close button?<a class="h-anchor" href="#should-the-paywall-have-a-close-button" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#should-the-paywall-have-a-close-button}

Yes, a small low-contrast one. No source we found publishes a measured lift for delaying the close button, and a visible exit lets you show an exit offer. Always include Restore.

### Can I A/B test paywalls on iOS?<a class="h-anchor" href="#can-i-ab-test-paywalls-on-ios" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-ab-test-paywalls-on-ios}

Yes. Superwall reports that Apple said remote paywall updates and A/B tests are allowed, and that every variant must still follow the guidelines ([Superwall](https://superwall.com/blog/external-checkout-a-b-testing-and-trial-toggles-confirmed-apples-rules-for-ios)).

### Does FullRevenue give me these paywalls?<a class="h-anchor" href="#does-fullrevenue-give-me-these-paywalls" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-fullrevenue-give-me-these-paywalls}

FullRevenue has templates for most of this pattern, a visual editor, AI generation, targeting and A/B experiments. Multi-screen navigation inside one paywall and an exit-offer editor are not built yet, as the [paywalls guide](https://up.vocostar.com/docs/guides/paywalls) says.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
