---
title: "FullRevenue blog"
description: "Posts from the FullRevenue team about building FullRevenue Cloud, an open-source backend for in-app purchases that works with the RevenueCat SDK."
url: https://up.vocostar.com/blog
---

# FullRevenue blog

Posts from the team building FullRevenue, an open-source (AGPL-3.0) backend for in-app purchases and subscriptions that works with the RevenueCat SDK, free to start on [FullRevenue Cloud](https://up.vocostar.com/signup). Newest first.

## 2026-11-23
- [Google Play refunds after 3 days: how to acknowledge purchases](https://up.vocostar.com/blog/google-play-acknowledge-purchases.md): which purchases need acknowledgement (new subscriptions, plan changes, resubscribes, prepaid plans, non-consumables), why pending purchases start the clock later, Node.js server code, `completePurchase` in Flutter, and how to find purchases you missed.
- [How to build a paywall in Flutter that passes App Review](https://up.vocostar.com/blog/flutter-paywall.md): what Apple and Google require on the screen, a custom widget with store prices and a full trial sentence, a remote paywall with `PaywallView` and `presentPaywallIfNeeded`, how to choose, and how to test.
- [Family Sharing for in-app subscriptions: iOS setup and Android](https://up.vocostar.com/blog/family-sharing-in-app-subscriptions.md): turning it on (and why it cannot be undone), StoreKit 2 `ownershipType`, the `SUBSCRIBED` and `REVOKE` notifications, keeping shared access out of revenue charts, and a family plan for Google Play.

## 2026-11-16
- [How to sync subscription status to your own backend](https://up.vocostar.com/blog/sync-subscription-status-to-your-backend.md): why the app alone cannot gate server features, the webhook as a trigger followed by one customer lookup, `logIn` with your own user ID, an Express receiver and SQL table, idempotency, a nightly check, and FullRevenue webhooks.
- [How to check subscription status in StoreKit 2](https://up.vocostar.com/blog/storekit-2-check-subscription-status.md): `Transaction.currentEntitlements` and `Product.SubscriptionInfo.Status`, the five renewal states, renewal info, SwiftUI's `subscriptionStatusTask`, what the device cannot tell you, and pitfalls developers report.
- [How to submit your first in-app purchase for App Review](https://up.vocostar.com/blog/submit-first-in-app-purchase-for-review.md): Apple's rule that the first item of each type ships with a new app version, the product states and metadata, rejections under 2.1(b), 3.1.1 and 3.1.2, sandbox purchases during review, a checklist, and how Google Play differs.

## 2026-11-09
- [Leave RevenueCat with a Flutter or React Native app](https://up.vocostar.com/blog/leave-revenuecat-flutter-react-native.md): what RevenueCat costs a two-store app at $30K to $100K a month, the `setProxyURL` change for Flutter, React Native and Expo, the dual run for both stores, Google Play purchase tokens, and what does not move.
- [How to get App Store transaction history in Node.js](https://up.vocostar.com/blog/app-store-transaction-history-nodejs.md): the In-App Purchase key, Apple's Node.js library with the V2 endpoint, paging and filters, the 50-per-second rate limit, error `4040010`, and keeping the data current.
- [Google Play pending purchases: how to handle them](https://up.vocostar.com/blog/google-play-pending-purchases.md): enabling pending purchases, the Kotlin listener, catching payments that clear while the app is closed, server checks and acknowledgement in Node.js, and the slow test cards.

## 2026-11-02
- [Why in-app products fail to load on iOS and Android](https://up.vocostar.com/blog/in-app-products-not-loading.md): how to log which product failed, the iOS causes from the Paid Apps Agreement to the StoreKit configuration file, the Android causes from testing tracks to `NO_ELIGIBLE_OFFER`, and what empty offerings mean.
- [How to sell credits in an AI app with in-app purchases](https://up.vocostar.com/blog/sell-credits-in-app-purchases.md): credit packs as consumables, Apple's no-expiry rule, Google's three-day consume rule, a server ledger with Node.js and SQL, refunds, and FullRevenue's in-app currencies.
- [Apple win-back offers: setup, eligibility and StoreKit code](https://up.vocostar.com/blog/apple-win-back-offers.md): the eligibility rules and limits, setup in App Store Connect, StoreKit 2 code for your own paywall, sandbox tests, what your server sees, and Google Play's developer determined offers.

## 2026-10-26
- [Google Play Billing Library 8: deadline and migration](https://up.vocostar.com/blog/google-play-billing-library-8-migration.md): the August 31, 2026 deadline and the November 1 extension, the APIs version 8 removed, the Kotlin to change, the RevenueCat and Flutter package versions to pick, and the consumable restore gap.
- [How to look up an in-app purchase by order ID](https://up.vocostar.com/blog/look-up-purchase-by-order-id.md): where customers find App Store and Google Play order IDs, Apple's Look Up Order ID and Google's Orders API in Node.js, and how to give the purchase back to the right account.
- [What happens if your in-app purchase vendor shuts down](https://up.vocostar.com/blog/in-app-purchase-vendor-shutdown.md): what Apple and Google keep running, what stops, what Glassfy customers faced, the data a move needs, and six steps to take now.

## 2026-10-19
- [How to export your data from RevenueCat](https://up.vocostar.com/blog/export-data-from-revenuecat.md): the four RevenueCat exports, what each one holds, why none of the self-service ones carries Google Play purchase tokens, and the order of steps that keeps every subscriber's access during a move.
- [How to handle StoreKit 2 Transaction.updates](https://up.vocostar.com/blog/storekit-2-transaction-updates.md): start one listener at launch, verify, grant access and then finish, with a complete Swift store class, Ask to Buy, refunds, five common mistakes and what the RevenueCat SDK does for you.
- [How to handle Google Play refunds and chargebacks](https://up.vocostar.com/blog/google-play-refunds-and-chargebacks.md): the voided purchase notification and the Voided Purchases API, cancel vs revoke vs refund, Node.js code for both signals, and how FullRevenue records each refund.

## 2026-10-02
- [react-native-iap vs expo-iap vs react-native-purchases: which to use](https://up.vocostar.com/blog/react-native-iap-vs-expo-iap-vs-react-native-purchases.md): what each React Native package does, which ones run in Expo Go, the server each one needs, code side by side, cost, and when each one fits.
- [How to check free trial eligibility on iOS and Android](https://up.vocostar.com/blog/free-trial-eligibility-ios-android.md): Apple's one-trial-per-group rule, how Google Play filters offers, StoreKit 2 and RevenueCat SDK code, and what the paywall button should say.
- [How to sell a lifetime purchase next to a subscription](https://up.vocostar.com/blog/lifetime-purchase-and-subscriptions.md): a non-consumable and a one-time product on one entitlement, what to do when a subscriber buys lifetime, refunds, Family Sharing and restore.
- [How to share one subscription across iOS, Android and the web](https://up.vocostar.com/blog/share-subscription-across-ios-android-web.md): one account ID, one entitlement, what Apple guideline 3.1.3(b) and Google Play's payments policy allow, how to avoid double billing, and where the manage button goes.
- [Restore purchases on iOS and Android: what App Review wants](https://up.vocostar.com/blog/restore-purchases-ios-android.md): Apple's restore rule, when to call AppStore.sync, queryPurchasesAsync and the three-day rule, restorePurchases vs syncPurchases, and who owns a restored purchase.
- [Flutter in_app_purchase vs purchases_flutter: which to use](https://up.vocostar.com/blog/flutter-in-app-purchase-vs-purchases-flutter.md): what each package does, the server in_app_purchase needs, code side by side, cost, and when each one fits.
- [Do you still need RevenueCat with StoreKit 2?](https://up.vocostar.com/blog/storekit-2-vs-revenuecat.md): StoreKit 2 handles purchases on the device. See what it covers, what still needs a server, and how to choose between building, RevenueCat and open source.
- [Subscription app metrics that matter: MRR, churn, LTV and more](https://up.vocostar.com/blog/subscription-app-metrics.md): the subscription app metrics to track: MRR, churn, trial conversion, LTV and refunds. Plain definitions, worked examples, benchmarks and a link to every chart.
- [How to price a subscription app in 2026: plans, trials, regions](https://up.vocostar.com/blog/subscription-app-pricing-guide.md): price a subscription app with data: median prices, plans, trial length, regional pricing, price increase consent on both stores, and how to test prices.
- [Paywall A/B testing: what to test, sample size, results](https://up.vocostar.com/blog/paywall-ab-testing-guide.md): what to test first on a paywall, how many customers each variant needs, how long to run and how to read chance to win, using FullRevenue experiments.
- [How to reduce subscription churn: voluntary and involuntary](https://up.vocostar.com/blog/reduce-subscription-churn.md): cut subscription churn with a billing grace period, a cancellation flow with an offer, Apple Retention Messaging and win-back campaigns, set up in FullRevenue.
- [Billing grace period and account hold: recover failed renewals](https://up.vocostar.com/blog/billing-grace-period-and-retry.md): how Apple and Google handle a failed renewal: grace period, billing retry and account hold. See both timelines, the events to watch and how to keep subscribers.
- [Web-to-app funnels: quiz, checkout and app access](https://up.vocostar.com/blog/web-to-app-funnels.md): how to build a web-to-app funnel: an ad, a quiz, Stripe checkout, then a redemption link that gives the app access, with Meta and TikTok attribution.
- [iOS subscription offer codes: create, redeem and track](https://up.vocostar.com/blog/ios-subscription-offer-codes.md): how App Store offer codes work for subscriptions: create one-time-use or custom codes, share them, redeem them in your app, and track every redemption.
- [iOS promotional offers: how the signature works and how to sign](https://up.vocostar.com/blog/ios-promotional-offers-signature.md): promotional offers need a signature from your server. See the seven signed fields, a Node.js example, the StoreKit 2 call and how FullRevenue signs it.
- [Google Play base plans and offers explained for iOS developers](https://up.vocostar.com/blog/google-play-base-plans-and-offers.md): a Google Play subscription holds base plans and offers. See how they map to iOS groups, products and offers, how eligibility works, and how to buy one.
- [Subscription upgrades and downgrades: iOS levels, Play proration](https://up.vocostar.com/blog/subscription-upgrades-downgrades.md): how subscription upgrades, downgrades and crossgrades work: iOS subscription groups and levels, Google Play replacement modes, proration, code and events.
- [Test in-app purchases: StoreKit, sandbox, TestFlight and Play](https://up.vocostar.com/blog/sandbox-testing-in-app-purchases.md): test subscriptions without real money: StoreKit configuration files, sandbox accounts, TestFlight, Play license testers and a Test Store with no store at all.
- [Apple's Retention Messaging API: setup, approval and offers](https://up.vocostar.com/blog/apple-retention-messaging-api.md): how Apple's Retention Messaging API shows a message or offer on the App Store cancel screen, what approval you need and how to set it up in FullRevenue.
- [Migrate from Adapty to an open-source backend (FullRevenue)](https://up.vocostar.com/blog/migrate-from-adapty.md): move an app from Adapty to FullRevenue: swap the SDK, re-sync active subscribers from store receipts, reroute store notifications and run both side by side.
- [Migrate from Qonversion to an open-source backend (FullRevenue)](https://up.vocostar.com/blog/migrate-from-qonversion.md): move an app from Qonversion to FullRevenue: swap the SDK, rebuild the catalog, re-sync active subscribers from receipts and run both backends side by side.
- [Move off Superwall: keep its paywalls or replace them](https://up.vocostar.com/blog/migrate-from-superwall.md): Superwall is a paywall layer plus a subscription layer. Learn how to move the backend to FullRevenue, replace the paywalls, or do both, and what each path costs.

## 2026-10-01
- [Paywall best practices for 2026: what the data says](https://up.vocostar.com/blog/paywall-best-practices-2026.md): the pattern that wins in 2026 and the sourced numbers behind each part, with links to seven deep dives.
- [Hard paywall vs freemium: conversion and revenue data](https://up.vocostar.com/blog/hard-paywall-vs-freemium.md): 10.7% against 2.1% median Day-35 conversion, $3.09 against $0.38 revenue per install, and the refund trade-off.
- [Free trial timeline paywall: why it works and how to build it](https://up.vocostar.com/blog/free-trial-timeline-paywall.md): the "how your free trial works" timeline, what to write in each step, and how to build it.
- [Apple free trial toggle rejection: what to ship instead (2026)](https://up.vocostar.com/blog/apple-free-trial-toggle-rejection.md): guideline 3.1.2, what Apple rejects, the guideline numbers that matter, and compliant alternatives.
- [Onboarding quiz before a paywall: steps, order and why it works](https://up.vocostar.com/blog/onboarding-quiz-before-paywall.md): the Cal AI pattern, with the stages in order and the median step where paywalls appear.
- [Weekly vs annual subscriptions: which earns more in 2026](https://up.vocostar.com/blog/weekly-vs-annual-subscriptions.md): weekly plans earn 55.5% of revenue, annual leads in health and fitness, and how to show both.
- [Multi-page paywalls vs single page: the 2026 data and layout](https://up.vocostar.com/blog/multi-page-paywalls.md): 12.41% against 9.07% conversion, a three-page layout, and what FullRevenue supports today.
- [Paywall exit offers: discount after a cancelled purchase](https://up.vocostar.com/blog/paywall-exit-offers.md): 17% of revenue from abandon offers, the App Store rules, and how to build one.
- [RevenueCat pricing in 2026, explained (and how to pay less)](https://up.vocostar.com/blog/revenuecat-pricing-explained.md): 1% of all tracked revenue once you pass $2,500, worked bills from $5K to $1M, and the options.
- [Add subscriptions to a SwiftUI app](https://up.vocostar.com/blog/swiftui-subscriptions-tutorial.md): StoreKit 2 products, the FullRevenue SDK, a paywall, entitlement checks and restore.
- [Flutter in-app purchases and subscriptions](https://up.vocostar.com/blog/flutter-in-app-purchases-tutorial.md): the FullRevenue SDK for Flutter from install to a tested purchase on iOS, Android and the web.
- [React Native and Expo subscriptions](https://up.vocostar.com/blog/react-native-expo-subscriptions-tutorial.md): the FullRevenue SDK for React Native in a development build, purchase, restore and testing.
- [Android subscriptions with Google Play Billing](https://up.vocostar.com/blog/android-google-play-billing-subscriptions.md): Kotlin, base plans, the Play service account, real-time developer notifications and the FullRevenue SDK.
- [App Store Server Notifications V2](https://up.vocostar.com/blog/app-store-server-notifications-v2.md): setup and every notification type, explained.
- [Server-side in-app purchase validation](https://up.vocostar.com/blog/server-side-receipt-validation.md): the App Store Server API, Google's subscriptionsv2, and when to build or use a server.
- [Apple refund requests and CONSUMPTION_REQUEST](https://up.vocostar.com/blog/apple-refund-requests-consumption-info.md): what Apple asks for, the deadline, and how to answer automatically.
- [Selling iOS subscriptions on the web with Stripe](https://up.vocostar.com/blog/web-checkout-for-ios-apps-stripe.md): the US ruling, the web-to-app flow and unlocking web purchases in the app.
- [Running your own in-app purchase server](https://up.vocostar.com/blog/self-hosted-in-app-purchase-server.md): for teams that must run their own server.

## 2026-09-30
- [Introducing FullRevenue](https://up.vocostar.com/blog/introducing-fullrevenue.md): what we are building, why, and what it does today.
- [How RevenueCat compatibility works](https://up.vocostar.com/blog/how-revenuecat-compatible-works.md): the SDK endpoints, the error-code rule that protects purchases, the contract tests, and response signing byte by byte.
- [Migrating from RevenueCat without losing a subscriber](https://up.vocostar.com/blog/migrating-from-revenuecat-without-data-loss.md): import, keep your public keys, run both side by side, verify, then switch.
- [Run FullRevenue locally in 5 minutes](https://up.vocostar.com/blog/self-host-fullrevenue-in-5-minutes.md): Docker Compose, a seeded project, a first Test Store purchase with `curl` and a webhook to your laptop.
- [Why we forked the RevenueCat SDKs](https://up.vocostar.com/blog/why-we-forked-the-revenuecat-sdks.md): ten MIT forks, what the patches change, why import names stay the same, and how the forks keep up with upstream.
