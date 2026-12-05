+++
title = "Web-to-app funnels: quiz, checkout and app access | FullRevenue Blog"
description = "How to build a web-to-app funnel: an ad, a quiz, Stripe checkout, then a redemption link that gives the app access, with Meta and TikTok attribution."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "web-to-app-funnels"
path = "/blog/web-to-app-funnels"
active_nav = "/blog"
og_type = "article"
image = "og/blog/web-to-app-funnels.png"
image_width = 1200
image_height = 630
image_alt = "Web-to-app funnels: quiz, checkout and app access | FullRevenue Blog"
modified = "2026-11-23"
+++


# Web-to-app funnels: quiz, checkout and app access {#web-to-app-funnels-quiz-checkout-and-app-access}

A web-to-app funnel sends a visitor from an ad to a web quiz, takes payment on a web checkout, and then gives the subscription to your app with a link. The visitor answers questions, sees plans, pays on Stripe Checkout, and opens the app through a redemption link. The app passes that link to the RevenueCat SDK, and FullRevenue moves the purchase to the app's user, so the entitlement is active at once, even if the buyer paid before they installed the app.

This post covers the flow, how to build each step in FullRevenue, how redemption works, and how funnel events reach Meta and your ad reporting. FullRevenue's own docs describe the product details. Facts about Apple, Meta and TikTok link to their pages and were checked in October 2026.

![Six steps from an ad click to app access: ad click, quiz, paywall, Stripe checkout, redemption link, app opens](/blog/assets/web-to-app-funnels/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **The flow:** ad click, quiz, email, plans, Stripe Checkout on your own account, a success page with an **Open the app** button, and a redemption link that the app passes to `redeemWebPurchase`.
- **What FullRevenue adds:** a funnel builder with five step types, a public URL, step-by-step analytics, answers saved as customer attributes, and funnel events sent to Meta, Google Tag Manager, Branch, AppsFlyer and your webhooks.
- **Attribution:** every funnel event carries the ad click ids from the landing URL (`fbclid`, `gclid`, `ttclid` and others), and FullRevenue builds Meta's `fbc` value from `fbclid`.
- **TikTok:** FullRevenue records `ttclid` but has no TikTok connector. Send the event to TikTok's Events API from a webhook handler.
- **Rules:** inside an app, Apple's guideline 3.1.1(a) decides where you may link to the web. In the US storefront no entitlement is needed.
- **Cost:** FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. Stripe charges its own fees.

## Why build the purchase on the web?<a class="h-anchor" href="#why-build-the-purchase-on-the-web" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#why-build-the-purchase-on-the-web}

You keep more of each sale, and you can show a longer story than a store paywall allows. Our post on [selling iOS subscriptions on the web with Stripe](/blog/web-checkout-for-ios-apps-stripe) covers the US ruling, the fee math and the timeline.

The rule to know: Apple's App Review Guidelines say entitlements for external purchase links are not required for buttons, external links or calls to action in United States storefront apps. In all other storefronts apart from the US, apps may not direct customers to purchasing mechanisms other than in-app purchase, except through StoreKit External Purchase Link Entitlements in specific storefronts ([Apple](https://developer.apple.com/app-store/review/guidelines/)). A funnel that starts from an ad or your website is outside the app, and a link to it from inside an iOS app falls under that guideline. This is not legal advice, and the court case behind it is still live.

## How does the funnel work in FullRevenue?<a class="h-anchor" href="#how-does-the-funnel-work-in-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-the-funnel-work-in-fullrevenue}

A funnel is a few screens in a row. Open **Funnels**, select **Create funnel**, edit the steps, check the phone preview and select **Publish**. The funnel then lives at a public URL such as `https://up.vocostar.com/pay/scanner/focus-quiz`, and visitors pay on Stripe Checkout ([funnels guide](https://up.vocostar.com/docs/guides/funnels)).

![The FullRevenue funnel builder with a question step, a phone preview and step properties](/blog/assets/web-to-app-funnels/funnel-builder.png)

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Step type</th>
<th>What the visitor sees</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>question</code></td>
<td>One question with 1 to 8 answers</td>
</tr>
<tr>
<td><code>info</code></td>
<td>A short text, with an optional image</td>
</tr>
<tr>
<td><code>email</code></td>
<td>An email field</td>
</tr>
<tr>
<td><code>paywall</code></td>
<td>The offering's web plans and the pay button</td>
</tr>
<tr>
<td><code>success</code></td>
<td>The end page after payment</td>
</tr>
</tbody>
</table></div>

A funnel has 1 to 30 steps, exactly one paywall and one success step, with the paywall before the success step. You can start from a starter template (a question, an info step, an email step, the paywall and the success step), from a blank funnel, or describe it and let **Build with AI** draft it. Nothing is published until you publish.

**Paths.** An answer can jump to another step. In the example in the guide, "Sleep better" skips to a sleep tip while the other answers go to the plan step.

**Answers become attributes.** Give a question an `attribute`, such as `goal`. When the visitor pays, the answer is saved on the customer under that name, and it reaches the app user when the purchase is redeemed. Only the question's own option labels are saved, so a visitor cannot write free text into an attribute. Use them to personalize the app after sign-up.

**Email.** The address goes to Stripe Checkout as `customer_email` and becomes the customer's `$email` attribute. The redemption link is emailed there.

For the quiz itself, our post on the [onboarding quiz before a paywall](/blog/onboarding-quiz-before-paywall) covers the stages and the order.

You need four things first: a connected Stripe account with a restricted key, a web config, web products and an offering that holds them. The [web billing guide](https://up.vocostar.com/docs/guides/web-billing) walks through all four. FullRevenue runs every payment on your own Stripe account, and it has been tested against a mocked Stripe API, so run a Stripe test-mode purchase before you send traffic.

## How does a web purchase reach the app?<a class="h-anchor" href="#how-does-a-web-purchase-reach-the-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-a-web-purchase-reach-the-app}

Through a redemption link. A buyer who paid on the web without an app user id gets a link to open on their phone. The link opens your app, your app passes it to the SDK's `redeemWebPurchase`, and FullRevenue moves the purchase to the app's user ([redemption links](https://up.vocostar.com/docs/guides/redemption-links)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Form</th>
<th>Looks like</th>
<th>Where it is used</th>
</tr>
</thead>
<tbody>
<tr>
<td>Deep link</td>
<td><code>scanner://redeem_web_purchase?redemption_token=frrt_…</code></td>
<td>Opens the app. The SDK parses it</td>
</tr>
<tr>
<td>https link</td>
<td><code>https://up.vocostar.com/pay/r/frrt_…</code></td>
<td>Emails and QR codes. It shows <strong>Open the app</strong> and store buttons</td>
</tr>
</tbody>
</table></div>

The buyer gets the link on the success page, by email when Stripe has their address, and as `redemption_url` on your own page when the success mode is `redirect`. A link works for 24 hours by default.

Your app does three things:

1. **Register the URL scheme** in `Info.plist` on iOS or an intent filter on Android.
2. **Call `logIn`** first if the app has accounts, so the purchase lands on the signed-in user.
3. **Redeem the link.** In Swift, `url.asWebPurchaseRedemption` parses it and `Purchases.shared.redeemWebPurchase(redemption)` redeems it.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>SDK result</th>
<th>What happened</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>success</code></td>
<td>The purchase is on the app's user. A repeat by the same customer also succeeds</td>
</tr>
<tr>
<td><code>invalidToken</code></td>
<td>The token is unknown or malformed (code 7849)</td>
</tr>
<tr>
<td><code>purchaseBelongsToOtherUser</code></td>
<td>Another customer already redeemed it (code 7852)</td>
</tr>
<tr>
<td><code>expired</code></td>
<td>The link is older than the window. FullRevenue emails a new one (code 7853)</td>
</tr>
<tr>
<td><code>error</code></td>
<td>A network or server problem. Show an error and let the buyer retry</td>
</tr>
</tbody>
</table></div>

FullRevenue stores only the hash of each token. It sends a `PURCHASE_REDEEMED` webhook once, with the funnel id in `workflow_id`, so your backend can tell funnel buyers apart. Buyers whose app user id the page already knew (through `?app_user_id=`) need no redemption link.

## How do you attribute funnel visits to Meta and TikTok?<a class="h-anchor" href="#how-do-you-attribute-funnel-visits-to-meta-and-tiktok" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-attribute-funnel-visits-to-meta-and-tiktok}

Turn on the funnel event types on each integration, and every step reaches the network with the ad click id attached. Funnel events are opt-in: add `funnel_viewed`, `funnel_step_completed` and `funnel_purchase` to the integration's event types ([integrations guide](https://up.vocostar.com/docs/guides/integrations#funnel-events-to-ad-networks)).

![A table: a funnel purchase becomes Purchase in Meta, purchase in Google Tag Manager, PURCHASE in Branch, fr_funnel_purchase in AppsFlyer, and ttclid in click_ids for TikTok](/blog/assets/web-to-app-funnels/events.svg)

**Meta.** Funnel events go to Meta's Conversions API as website events. Meta's API takes web, app, business messaging and offline events ([Meta](https://developers.facebook.com/docs/marketing-api/conversions-api/)). It requires `event_source_url` for website events ([Meta](https://developers.facebook.com/docs/marketing-api/conversions-api/parameters/server-event)), and FullRevenue sends the funnel page address. FullRevenue builds `fbc` from the landing URL's `fbclid`, in Meta's format `fb.<subdomain index>.<creation time>.<fbclid>` ([Meta](https://developers.facebook.com/docs/marketing-api/conversions-api/parameters/fbp-and-fbc)), plus an `external_id` that is the SHA-256 of the visitor's app user id. A funnel purchase arrives as `Purchase` with the US dollar value, a finished email step as `Lead` and a viewed funnel as `ViewContent`.

**Google Ads and GA4.** The Google Tag Manager integration sends GA4 events whose `page_location` is the funnel page with its `utm_*` parameters and `gclid`, `gbraid` or `wbraid`.

**TikTok.** FullRevenue reads `ttclid` from the landing URL and attaches it to every funnel event as `click_ids`, and `FUNNEL_PURCHASE` carries `revenue_usd` and `currency`. It has no TikTok connector today. Create a webhook for the funnel events and forward them from your server to TikTok's Events API, which accepts web, app and offline events and recommends running with the TikTok Pixel using event deduplication ([TikTok](https://ads.tiktok.com/help/article/events-api?lang=en)).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/integrations/webhooks</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Funnels","url":"https://api.example.com/webhooks/funnels","event_types":["funnel_viewed","funnel_step_completed","funnel_purchase","initial_purchase"]}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

**Privacy.** While at least one integration asks for funnel events, each event also stores the page address. The visitor's IP address and user agent are stored only while the integration is Meta or Branch, and they are deleted after 7 days. Visitors whose browser sends Global Privacy Control (`Sec-GPC: 1`) get no IP, user agent, page address or click ids. Mention the IP address and ad click ids in your privacy policy. Adjust, Kochava, Singular, Tenjin and Airbridge never get funnel events, because they match mobile device ids that a web visitor does not have.

## How do you read funnel results?<a class="h-anchor" href="#how-do-you-read-funnel-results" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-do-you-read-funnel-results}

The **Analytics** tab shows views, checkouts, purchases, conversion (purchases divided by views) and revenue for the last 7, 30 or 90 days. It also shows each step's viewers, completions and drop-off, which is one minus completed divided by viewed. Drop-off tells you which question loses people.

![The FullRevenue funnel analytics tab with views, checkouts, purchases, conversion and step drop-off, using demo data](/blog/assets/web-to-app-funnels/funnel-analytics.png)

Read it in this order: the step with the highest drop-off first, then paywall to checkout, then checkout to purchase. Each visitor gets an anonymous app user id when the page loads, so analytics tools see one user from the first view to the purchase. The [funnels feature page](https://up.vocostar.com/features/funnels) and [web billing page](https://up.vocostar.com/features/web-billing) list the details.

## What is not built yet?<a class="h-anchor" href="#what-is-not-built-yet" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-not-built-yet}

- **A/B tests of funnel steps** and a template gallery. Test the paywall step with offerings ([paywall A/B testing guide](/blog/paywall-ab-testing-guide)).
- **Image upload.** Use an https image URL.
- **Funnel events to Adjust, Kochava, Singular, Tenjin and Airbridge.** They match mobile device ids only.
- **A TikTok connector.** Use a webhook for now.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. Create a free project and connect Stripe ([web billing guide](https://up.vocostar.com/docs/guides/web-billing)).
2. Add a web config, web products and an offering.
3. Build the funnel under **Funnels** and publish it.
4. Register your URL scheme and add `redeemWebPurchase` to the app.
5. Turn on funnel events for Meta or Google, and a webhook for TikTok.
6. Run a test-mode purchase, then send traffic.

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup). Pro costs $0 until your apps make $10,000 a month. A single-page option, a [purchase link](https://up.vocostar.com/features/purchase-links), skips the steps. The [web-to-app solution page](https://up.vocostar.com/solutions/web-to-app) gives the overview.

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### What is a web-to-app funnel?<a class="h-anchor" href="#what-is-a-web-to-app-funnel" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-a-web-to-app-funnel}

It is a web flow that sells a subscription before the user opens the app. A visitor answers a quiz, sees plans and pays on Stripe Checkout, then opens the app through a link that redeems the purchase and grants access.

### How does the app know someone paid on the web?<a class="h-anchor" href="#how-does-the-app-know-someone-paid-on-the-web" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-does-the-app-know-someone-paid-on-the-web}

The buyer opens a redemption link. The app passes it to `redeemWebPurchase`, and FullRevenue moves the purchase to the signed-in user. If the buyer paid before installing, the entitlement is active as soon as they redeem.

### Can I track TikTok and Meta ads in the funnel?<a class="h-anchor" href="#can-i-track-tiktok-and-meta-ads-in-the-funnel" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-track-tiktok-and-meta-ads-in-the-funnel}

Yes for Meta, through the Conversions API with `fbc` built from `fbclid`. For TikTok, FullRevenue records `ttclid` and sends it in webhooks, and you forward the event to TikTok's Events API yourself.

### Does Apple allow linking to web checkout?<a class="h-anchor" href="#does-apple-allow-linking-to-web-checkout" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-apple-allow-linking-to-web-checkout}

In the US storefront, Apple's guidelines say no entitlement is needed for buttons or external links in apps. In other storefronts, links need a StoreKit External Purchase Link Entitlement in specific storefronts. Check the current guideline before you ship.

### What if the redemption link expires?<a class="h-anchor" href="#what-if-the-redemption-link-expires" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-if-the-redemption-link-expires}

The SDK answers `expired`, and FullRevenue emails a new link, at most once an hour per purchase. If the buyer gave no email, no message is sent and they should contact support.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
