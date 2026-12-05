---
title: "How to reduce subscription churn: voluntary and involuntary"
description: "Cut subscription churn with a billing grace period, a cancellation flow with an offer, Apple Retention Messaging and win-back campaigns, set up in FullRevenue."
url: https://up.vocostar.com/blog/reduce-subscription-churn
---

# How to reduce subscription churn: voluntary and involuntary

Subscription churn has two causes with two sets of fixes. Voluntary churn is a customer turning off auto-renew, and you fight it with a cancellation survey, a retention offer, Apple's cancel-screen message and win-back campaigns. Involuntary churn is a payment that fails at renewal, and you fight it with a billing grace period, the stores' retry windows and a prompt to update the card. On Google Play, 31% of cancellations come from billing errors, against 14% on the App Store.

This post shows each fix, what it does, and where to set it up in FullRevenue. The numbers come from RevenueCat's 2026 report and from Apple's and Google's docs, checked in October 2026.

![Two kinds of churn: voluntary churn and involuntary churn, each with its fixes](https://up.vocostar.com/blog/assets/reduce-subscription-churn/cover.svg)

## The short answer

- **Know which churn you have.** RevenueCat's State of Subscription Apps 2026 reports that 31% of Google Play cancellations are billing errors, against 14% on the App Store ([RevenueCat](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)). If you have more Android users, start with involuntary churn.
- **Turn on a billing grace period.** Apple offers 3, 16 or 28 days, and retries a failed renewal for up to 60 days ([Apple](https://developer.apple.com/app-store/subscriptions/)).
- **Ask before they leave.** Show a survey and a promotional offer in the Customer Center cancel flow. Apple allows up to 10 promotional offers per subscription (same Apple source).
- **Use Apple's cancel screen.** The Retention Messaging API shows your message or offer on Apple's Confirm Cancellation page ([Apple](https://developer.apple.com/documentation/retentionmessaging)). It needs Apple's approval.
- **Email lapsed subscribers once.** A win-back campaign sends one email per customer with a link back to the store, where Apple lists the offers they qualify for.
- **Measure it.** The churn, retention and cancel-reason charts show whether each fix works.

## What are voluntary and involuntary churn?

Voluntary churn happens when a customer decides to leave. Involuntary churn happens when a renewal payment fails and the customer never meant to leave.

| | Voluntary | Involuntary |
|---|---|---|
| What happens | The customer turns off auto-renew | The card declines, expires or has no funds |
| Signal | A cancellation event | A `BILLING_ISSUE` event |
| Best fixes | Survey, retention offer, Apple's cancel message, win-back | Grace period, retry window, card-update prompt |
| Chart to watch | Churn rate, cancel reasons | Subscription status (billing issue) |

Apple's own subscription guidance separates the two. For voluntary churn it suggests you detect that auto-renew is off and then present an offer or a cheaper tier, or run a survey. For involuntary churn it points to billing grace period and retry ([Apple](https://developer.apple.com/app-store/subscriptions/)).

When do customers cancel? RevenueCat found that over one third of users on annual plans turn off auto-renewal within the first month, and that 55% of trial cancellations on 3-day trials happen on Day 0 ([RevenueCat](https://www.revenuecat.com/blog/growth/subscription-app-trends-benchmarks-2026)). The early moments matter most, so test your first-week experience before the late-lifecycle tools.

## How do you cut involuntary churn?

Keep the customer's access on while the store tries to collect, and tell the customer. Both stores retry a failed payment for a while. You decide how long access stays on.

**Apple.** Enable the billing grace period in App Store Connect. Apple tries to recover the subscription while the subscriber keeps access, and says there is no gap in paid service or revenue if it recovers inside the grace period. The options are 3, 16 or 28 days, and weekly subscriptions cap at 6 days ([Apple Help](https://developer.apple.com/help/app-store-connect/manage-subscriptions/enable-billing-grace-period-for-auto-renewable-subscriptions)). When a renewal fails, Apple attempts recovery for 60 days in total ([Apple](https://developer.apple.com/app-store/subscriptions/)).

![A 60 day timeline: a grace period with access on, then billing retry without access](https://up.vocostar.com/blog/assets/reduce-subscription-churn/recovery-window.svg)

**Google Play.** Recovery is a grace period followed by an account hold. Users keep access during the grace period and lose it during the hold. You set both lengths in Play Console, and Google warns that lengths below the defaults may reduce the subscriptions recovered ([Google](https://developer.android.com/google/play/billing/subscriptions)). After expiry, users can resubscribe from the Play Store for up to one year (same source).

**What FullRevenue does.** The entitlement engine keeps access on during a grace period, and Active Subscriptions counts subscriptions in grace ([charts](https://up.vocostar.com/docs/guides/charts)). FullRevenue sends a `BILLING_ISSUE` webhook when payment fails ([webhooks](https://up.vocostar.com/docs/guides/webhooks)), so your backend or messaging tool can act on it. Use that event to show an in-app banner and send an email that says "Update your payment method". The [Subscription Status chart](https://up.vocostar.com/charts/subscription-status) splits subscriptions into set to renew, set to cancel and billing issue, so you see how many are at risk.

## How do you cut voluntary churn?

Meet the customer at the moment of cancellation with a reason to stay, and ask why they leave.

### Cancellation flow and retention offer

The Customer Center is the subscription screen the RevenueCat SDK shows in your app. It lets customers cancel, restore purchases and, on iOS, request refunds, and it can show a survey and promotional offers during the cancel path ([RevenueCat docs](https://www.revenuecat.com/docs/tools/customer-center)).

FullRevenue serves the Customer Center configuration. To add an offer:

1. Create a promotional offer in App Store Connect, or a developer-determined offer in Google Play Console, on each subscription you want to discount.
2. Open **Lifecycle > Retention > Customer Center** and select **New offer** under **Cancellation Retention Discount** or **Refunds Retention Discount**.
3. Write the title and subtitle the customer sees, pick the store and link each product to its offer id.

The SDK shows the offer before the customer finishes. On iOS it asks your server to sign the promotional offer, which FullRevenue does with your In-App Purchase key ([retention guide](https://up.vocostar.com/docs/guides/retention)).

![FullRevenue Retention Offers, Customer Center tab, with a Half off for 3 months cancellation offer](https://up.vocostar.com/blog/assets/reduce-subscription-churn/retention-customer-center.png)

Keep the discount bounded, such as half price for three months, so the price returns to normal on a known date. The [Customer Center survey chart](https://up.vocostar.com/charts/customer-center-survey-responses) shows the reasons customers give, and the [Google Play cancel reasons chart](https://up.vocostar.com/charts/google-play-cancel-reasons) shows Google's own survey answers.

### Apple's cancel screen

Apple's Retention Messaging API lets your server choose the message that appears on the Confirm Cancellation page after a customer taps Cancel Subscription in their Apple account. The message can be text, a suggested plan or a promotional offer ([Apple](https://developer.apple.com/documentation/retentionmessaging)). Apple's API is still described as a pre-release and needs Apple's approval for your developer account. Our [Retention Messaging guide](https://up.vocostar.com/blog/apple-retention-messaging-api.md) covers it.

### Win-back

Win-back works on customers who already left, so it never conflicts with the cancel flow.

- **Apple win-back offers** go to lapsed subscribers. Eligibility uses how long they paid and how long ago they left, with the offer shown on the Manage Subscriptions page, in an in-app offer sheet on iOS 18 and later, or through a link you send ([Apple Help](https://developer.apple.com/help/app-store-connect/manage-subscriptions/set-up-win-back-offers)). FullRevenue records each purchase's offer type, including `win_back`, and sends it as `offer_code` in webhooks ([win-back offers](https://up.vocostar.com/docs/guides/win-back-offers)).
- **Win-back campaigns** in FullRevenue email customers whose subscription ended between N and M days ago. Each customer gets a campaign's email once, with click tracking, an unsubscribe link and a count of customers who came back within 30 days. The button leads to the store, where Apple lists the offers the customer qualifies for, or to your own link ([win-back campaigns](https://up.vocostar.com/docs/guides/win-back-campaigns)).

![The FullRevenue win-back campaign editor with audience, email preview and results](https://up.vocostar.com/blog/assets/reduce-subscription-churn/winback-editor.png)

Customers need an email address in the `$email` attribute, and the email goes out once a day at the hour you choose, to at most 500 customers a day. See the [win-back feature page](https://up.vocostar.com/features/win-back) and the [Customer Center feature page](https://up.vocostar.com/features/customer-center).

## Which fix should you build first?

Start with the fix that matches your largest cause.

| Situation | Build first | Why |
|---|---|---|
| Many Android subscribers | Grace period and billing prompts | 31% of Google Play cancellations are billing errors |
| Many cancellations in week one | Survey in the Customer Center | You need the reasons before you offer anything |
| iOS-heavy, steady monthly churn | Retention offer, then Apple's cancel message | Both reach customers while they are still subscribed |
| Large pool of lapsed customers | Win-back campaign | It costs one email per customer |

## Do it with FullRevenue

1. Enable the billing grace period in App Store Connect and Play Console.
2. Connect a messaging tool or webhook to the `BILLING_ISSUE` event ([integrations](https://up.vocostar.com/docs/guides/integrations)).
3. Create a retention offer under **Lifecycle > Retention > Customer Center**.
4. Request access to Apple's Retention Messaging API if you want the cancel-screen message.
5. Start a win-back campaign under **Lifecycle > Win-back**.
6. Watch the [churn rate chart](https://up.vocostar.com/charts/churn-rate) and the [subscription retention chart](https://up.vocostar.com/charts/subscription-retention).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. The [metrics guide](https://up.vocostar.com/blog/subscription-app-metrics.md) defines each number.

## FAQ

### What is the difference between voluntary and involuntary churn?

Voluntary churn is a customer turning off auto-renew. Involuntary churn is a renewal payment that fails. They need different fixes: offers and surveys for the first, grace periods and card prompts for the second.

### How long is Apple's billing grace period?

You choose 3, 16 or 28 days, and weekly subscriptions cap at 6 days. Apple retries a failed renewal for up to 60 days in total.

### Does a retention offer work?

The offer is cheap to test. Apple allows up to 10 promotional offers per subscription, so you can compare discounts. FullRevenue's experiments compare two offerings, and the survey chart shows the reasons customers give.

### Can I show a message when someone cancels on the App Store?

Yes, with Apple's Retention Messaging API. Apple shows your message or offer on the Confirm Cancellation page. The API needs Apple's approval for your account, and Apple reviews each message.

### How do I win back users who already cancelled?

Use Apple win-back offers and an email campaign that links to the store. FullRevenue sends each customer a campaign's email once and counts reactivations within 30 days.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](https://up.vocostar.com/docs/sdks.md) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](https://up.vocostar.com/docs/getting-started/quickstart.md) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
