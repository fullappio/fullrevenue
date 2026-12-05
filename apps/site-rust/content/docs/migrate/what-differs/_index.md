+++
title = "What differs between FullRevenue and RevenueCat? | FullRevenue Docs"
description = "Every known difference as of 2026-10-01, from failed signature checks with the stock SDK to the few SDK calls that answer with a fixed reply and the features still\u2026"
template = "doc-migrate.html"
sort_by = "none"

[extra]
section = "migrate"
slug = "what-differs"
path = "/docs/migrate/what-differs"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What differs between FullRevenue and RevenueCat? {#what-differs-between-fullrevenue-and-revenuecat}

FullRevenue answers the RevenueCat SDKs, REST API v1 and v2, and webhook payloads in RevenueCat's shapes. Purchases, entitlements, offerings, paywalls, targeting and placements, experiments, Customer Center, virtual currencies and charts work the same, and the Amazon Appstore and Stripe stores, web billing and the lifecycle tools are built. The differences are: stock SDKs report failed signature checks, a few SDK calls answer with a fixed reply, two webhook event types are never sent, and a short list of features is still planned. This page lists every known difference as of 2026-10-01.

## SDK behaviour<a class="h-anchor" href="#sdk-behaviour" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sdk-behaviour}
**Signature checks (Trusted Entitlements)**
- The stock SDKs verify responses with RevenueCat's signing key, which FullRevenue cannot use. Every FullRevenue response reads as verification failed.
- iOS, Android and Unity default to informational: they log the failure and still grant access. Set disabled. React Native, Flutter and Kotlin Multiplatform default to disabled. Capacitor passes no default, so the native informational default applies. Cordova has no option. purchases-js does not verify.
- **Enforced mode fails every request** with a stock SDK against FullRevenue.
- FullRevenue signs responses with its own Ed25519 key when `FULLREVENUE_SIGNING_KEY` is set, and the FullRevenue forks trust FullRevenue Cloud's key. See [Trusted Entitlements](/docs/guides/trusted-entitlements).
- Source: [`prd/sdk-forks/PRD.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/sdk-forks/PRD.md), section 4.

**Traffic that bypasses the proxy URL in stock SDKs**
- Android sends diagnostics, paywall events and ad events to RevenueCat's hosts even with a proxy URL.
- purchases-js sends analytics events to RevenueCat unless you set `flags: { collectAnalyticsEvents: false }`.
- Flutter web ignores `setProxyURL`, so web calls still go to RevenueCat.
- The FullRevenue forks fix all three. Source: [`prd/sdk-forks/PRD.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/sdk-forks/PRD.md), section 2.

**SDK calls that answer with a fixed reply**
Every other SDK call does the real work, including Customer Center (configuration and support tickets), virtual currency balances, paywalls in the offerings response and in remote config, targeting and placements, and the paywall, Customer Center and ad events sent to `/v1/events`, which feed the [charts](/docs/guides/charts).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>SDK call</th>
<th>What FullRevenue answers</th>
<th>Effect in the app</th>
</tr>
</thead>
<tbody>
<tr>
<td>Remote config fallback (<code>GET /v1/config/{domain}</code>)</td>
<td>204, no body</td>
<td>None. The SDKs read remote config, including published paywalls, from <code>POST /v1/config/{domain}</code>, which answers with real data. The <code>GET</code> form is only for RevenueCat's fallback host, which the SDK never uses with a proxy URL</td>
</tr>
<tr>
<td>Diagnostics (<code>POST /v1/diagnostics</code>)</td>
<td>200 <code>{}</code>, then dropped</td>
<td>No effect</td>
</tr>
<tr>
<td>purchases-js Web Billing checkout (<code>rcb_</code> keys, <code>/rcbilling/v1/checkout/*</code>)</td>
<td>400 with code 7000 (7877 for a checkout session id); branding answers the app's name</td>
<td>The checkout fails with an error and is not retried. Sell on the web with FullRevenue's <a href="/docs/guides/web-billing">hosted checkout</a> instead</td>
</tr>
<tr>
<td>Rewarded ad verification (<code>pollRewardVerification</code>) for ad networks other than AdMob</td>
<td><code>status: pending</code></td>
<td>AdMob rewards are verified with Google's signed callback (see <a href="/docs/guides/ads">Ads</a>). Callbacks from AppLovin MAX, ironSource and Unity Ads are not built, so their rewards never read as verified</td>
</tr>
<tr>
<td>StoreKit 1 introductory-offer eligibility (<code>POST /v1/subscribers/{id}/intro_eligibility</code>)</td>
<td><code>null</code> for every product</td>
<td>Eligibility reads as unknown on StoreKit 1. StoreKit 2 checks eligibility on the device</td>
</tr>
<tr>
<td>SDK health report</td>
<td>Always "passed", with no checks</td>
<td>No effect</td>
</tr>
<tr>
<td>Identity-provider login (<code>/auth/login</code>, <code>/auth/token</code>, <code>/auth/revoke</code>)</td>
<td>No route</td>
<td>None for normal apps. Only the SDKs' internal token-login mode calls these, and no public SDK API turns it on</td>
</tr>
</tbody>
</table></div>

Sources: [`apps/server/src/routes/sdk.ts`](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/routes/sdk.ts) and the [SDK endpoint inventory](https://github.com/fullappio/fullrevenue/blob/main/prd/sdk-api/PRD.md#endpoint-inventory) (55 routed calls: 32 real, 23 fixed replies).

**Attribution and promotional offers work**
- `setAttributes` and the reserved setters, `collectDeviceIdentifiers` (FullRevenue fills in `$ip` and `$deviceVersion`), the deprecated Apple Search Ads `addAttributionData` and `enableAdServicesAttributionTokenCollection` are stored as the reserved attributes, such as `$mediaSource`, `$campaign` and the `$appleAds*` ids. FullRevenue looks the AdServices token up with Apple's attribution API. Apple returns campaign ids, not names.
- Promotional offers (`POST /v1/offers`) are signed with the App Store app's In-App Purchase key. Without the key the SDK gets code 7234 for that offer.
- Rewarded ad verification (`generateRewardVerificationToken`, `pollRewardVerification`) works with AdMob's server-side verification callback and FullRevenue's reward rules. AppLovin MAX, ironSource and Unity Ads callbacks are not verified yet. See [Ads](/docs/guides/ads#rewarded-ads).
- Web purchase redemption (`redeemWebPurchase`) and the iOS paywall's web checkout (`/rcbilling/v1/hosted-checkout`) work with FullRevenue's own web checkout on your Stripe account. See [Redemption links](/docs/guides/redemption-links) and [Sell on the web with Stripe](/docs/guides/web-billing).
- The full list of SDK calls and what each answers is in [`prd/sdk-api/PRD.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/sdk-api/PRD.md#endpoint-inventory).

**Stores and receipts**
- FullRevenue accepts purchases for App Store, Mac App Store, Google Play, Amazon Appstore, Stripe, Paddle, Roku, Samsung Galaxy Store and Test Store apps ([Amazon](/docs/guides/amazon-appstore), [Stripe](/docs/guides/stripe), [Paddle](/docs/guides/paddle), [Roku](/docs/guides/roku), [Galaxy Store](/docs/guides/galaxy-store)). Receipts for Web Billing (`rcb_`) apps answer HTTP 400 with code 7662. Paddle, Roku and Galaxy Store purchases are tested against copies of each store's API, not a real store account yet.
- Like RevenueCat, FullRevenue does not detect refunds of Amazon subscriptions. Stripe Connect OAuth ("Connect with Stripe") is not available on FullRevenue Cloud yet; save a restricted key and a webhook signing secret instead. FullRevenue sells on the web through your own Stripe account ([web billing](/docs/guides/web-billing)), not through RevenueCat Billing.
- purchases-js therefore works only with Test Store (`test_`) keys.
- StoreKit 1 receipts need the App Store in-app purchase key on the app. Without it FullRevenue answers code 7234 as HTTP 500, so the SDK retries after you add the key. For development, `allow_unsigned_receipts` skips this.
- The app-specific shared secret is stored but not used.
- Temporary failures, FullRevenue's or a store's, answer 5xx so the SDK retries. A 4xx means the purchase is permanently bad. See [Receipt errors: 4xx vs 5xx](/docs/help/receipt-errors-4xx-vs-5xx).

**Test Store**
- Test Store prices by currency use RevenueCat's endpoints (`POST …/products/{id}/test_store_prices`, `GET …/prices`, `PATCH …/prices/{currency}`) with the bodies RevenueCat's CLI sends. FullRevenue adds `DELETE …/prices/{currency}` to remove a currency, and `test_store_price` on product create and update to set the default price. The SDK shows the price in the customer's storefront currency, else the default ([Test Store](/docs/guides/test-store#prices-in-several-currencies)). `expand=indicative_price` gives the default, and App Store, Google Play and Stripe prices for other products ([store prices](/docs/guides/product-editor#store-prices-and-status-on-the-products-page)).
- Servers older than the 2026-09-30 fix send `cycle_count: null` in `GET /rcbilling/v1/subscribers/{id}/products`, and the native iOS SDK then reports "No base price found for product". Update the server if you see it.
- Test Store purchases are always sandbox purchases. See [Test Store](/docs/guides/test-store).

**Other SDK details**
- Unity has no public `SetProxyURL` method; use the **Proxy URL** field on the Purchases component. See [Unity](/docs/sdks/unity).
- Restores follow the project's `transfer_behavior`: `transfer` (default), `transfer_if_no_active`, `keep` or `share`. With `keep`, a restore of a receipt another user owns fails with code 7102. See [Customers and app user IDs](/docs/concepts/customers-and-app-user-ids#who-owns-a-restored-purchase).

## API<a class="h-anchor" href="#api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#api}
- **Keys:** the same prefixes as RevenueCat. Public app keys are `appl_`, `mac_`, `goog_`, `test_`, `amzn_`, `strp_`, `rcb_`, `pdl_`, `roku_` and `galx_`; secret keys are `sk_` and belong to one project. See [Projects, apps and API keys](/docs/concepts/projects-and-apps).
- **REST API v1:** all 15 endpoints, with RevenueCat's shapes. See [REST API v1](/docs/api/rest-v1).
- **REST API v2:** every one of RevenueCat's 128 v2 operations has a route, with RevenueCat's shapes, pagination and errors. 126 do the real work, including the 10 discount operations, which run FullRevenue's [web discounts](/docs/guides/web-discounts) as Stripe coupons. The 2 invoice operations exist only for RevenueCat Billing and answer on purpose: the list is empty and a file is 404. `restore_purchase_by_order_id` also accepts App Store order ids; `create_in_store` also creates Google Play subscriptions. See [REST API v2](/docs/api/rest-v2).
- **Extensions that RevenueCat's API does not have:** the import endpoints, `notification_forward_url` on apps, `POST /v2/projects/{project_id}/test_purchases`, store settings and credential checks, mass subscription extension, store prices and the [product editor](/docs/guides/product-editor), webhook delivery logs with retry, web billing (web config, web products, purchase links, funnels, domains), and ads (the Ads Overview, reward rules and the rewards ledger, AdMob). See [REST API extensions](/docs/api/extensions).
- **Dashboard sessions** can call `/v2` for every project you belong to; a secret key covers one project.
- **The importer** is FullRevenue's own; see [The importer](/docs/migrate/importer).

## Webhooks<a class="h-anchor" href="#webhooks" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#webhooks}
- **Payload:** RevenueCat's shape, `{ "api_version": "1.0", "event": { ... } }`, sent as a `POST` with JSON.
- **Headers:** an optional `Authorization` header you configure, plus `X-RevenueCat-Webhook-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256>` signed with your `whsec_...` secret, and `User-Agent: FullRevenue-Webhooks/1.0`.
- **Delivery:** only HTTP 200 counts as delivered. Failed deliveries retry after 5, 10, 20, 40 and 80 minutes, then stop. Each attempt times out after 60 seconds. You can retry by hand in the dashboard or the API.
- **Event types sent today (19 of 21):** `INITIAL_PURCHASE`, `RENEWAL`, `CANCELLATION`, `UNCANCELLATION`, `NON_RENEWING_PURCHASE`, `SUBSCRIPTION_PAUSED`, `EXPIRATION`, `BILLING_ISSUE`, `PRODUCT_CHANGE`, `SUBSCRIPTION_EXTENDED`, `REFUND_REVERSED`, `TRANSFER`, `PRICE_INCREASE_CONSENT_REQUIRED`, `PRICE_INCREASE_CONSENT_APPROVED`, `VIRTUAL_CURRENCY_TRANSACTION`, `EXPERIMENT_ENROLLMENT`, `PURCHASE_REDEEMED`, `TEST`, and `SUBSCRIBER_ALIAS` to webhooks whose filter names it.
- **FullRevenue's own types, opt-in:** `FUNNEL_VIEWED`, `FUNNEL_STEP_COMPLETED` and `FUNNEL_PURCHASE` from [funnels](/docs/guides/funnels), sent only to webhooks whose filter names them.
- **Accepted in filters but never sent:** `TEMPORARY_ENTITLEMENT_GRANT` (FullRevenue never grants unverified access during a store outage) and `INVOICE_ISSUANCE` (RevenueCat Billing only).
- **Refunds** arrive as `CANCELLATION` with `cancel_reason: "CUSTOMER_SUPPORT"` and a negative price.
- **Imported history sends no webhooks**, unless you import with `--emit-events`.
- **Integrations:** besides webhooks, events go to every tool of RevenueCat's integration catalogue (37 entries) plus BigQuery. Superwall, Appstack, SplitMetrics Acquire and SolarEngine publish no event API, so they get RevenueCat's webhook body at the URL they give you. See [Integrations](/docs/guides/integrations).

Details: [Webhooks](/docs/guides/webhooks) and [Webhook events](/docs/api/webhook-events). Source: [`apps/server/src/services/webhooks.ts`](https://github.com/fullappio/fullrevenue/blob/main/apps/server/src/services/webhooks.ts).

## Migration<a class="h-anchor" href="#migration" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#migration}
- **Not imported:** paywalls, targeting rules, experiments, virtual currency balances, integrations other than webhooks, and store credentials.
- **Refunded subscriptions import as expired**, because RevenueCat's [API v2](https://www.revenuecat.com/docs/api-v2) subscription object does not show refunds.
- **RevenueCat Billing subscriptions** keep renewing through RevenueCat; only their current access is imported.
- **Google Play purchase tokens** are not in RevenueCat's [API v2](https://www.revenuecat.com/docs/api-v2), which gives order ids. Until FullRevenue finds a token, the subscription is marked `needs_token_refresh` and the customer keeps access.

Source: [`prd/migration/PRD.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/migration/PRD.md).

## Features still planned, by tier<a class="h-anchor" href="#features-still-planned-by-tier" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#features-still-planned-by-tier}
Built since the first release: [paywalls](/docs/guides/paywalls) with a visual editor and an AI generator, [targeting and experiments](/docs/guides/targeting-and-experiments), 43 [charts](/docs/guides/charts) (RevenueCat's 42 plus App Store Save Outcomes), the [Customer Center editor](/docs/guides/customer-center), virtual currencies, the [Amazon Appstore](/docs/guides/amazon-appstore) and [Stripe](/docs/guides/stripe) stores, [web billing](/docs/guides/web-billing), [Refund Control](/docs/guides/refund-control), [retention offers](/docs/guides/retention), [win-back campaigns](/docs/guides/win-back-campaigns), the [support view](/docs/guides/support-integrations), [ads](/docs/guides/ads), all 37 [integrations](/docs/guides/integrations), [FullRevenue AI](/docs/guides/fullrevenue-ai), [failed-payment recovery](/docs/guides/payment-recovery), [full export and one-line moves between self-host and Cloud](/docs/guides/move-projects) and [Cloud billing](/docs/guides/cloud-billing) with two plans, Pro and Enterprise.

**Tier 1 (the current build), not finished**
- Google Play and Amazon Appstore sandbox purchases have not run end to end yet. A real App Store sandbox purchase ran end to end on an iPhone on 2026-10-02, real Stripe test-mode purchases, renewals, failed payments and refunds ran on 2026-10-03, and the FullRevenue SDK is published for every platform (see [SDK guides](/docs/sdks)). Store handling is tested against mocked store APIs, and Test Store purchases pass with the unmodified RevenueCat iOS and Android SDKs on a simulator and an emulator.

**Tier 2, still planned**
- Paywalls with several screens and navigation between them. Today a multi-page paywall is one screen with swipeable pages. Video uploads are not built (a video takes a URL), and exit offers and custom variables have no editor yet; they pass through the API.
- Memory and custom instructions for FullRevenue AI.

**Tier 3, still planned**
- An EU region on FullRevenue Cloud. Organizations, custom roles and single sign-on are built and are included with Pro on Cloud, or with an Enterprise licence when self-hosting; SCIM, data location settings, audit retention and compliance exports are built and come with Enterprise ([which plan has which feature](/docs/guides/enterprise)).
- High-availability self-host (Helm, Terraform, clustering).
- Web billing: "Connect with Stripe" (OAuth) on FullRevenue Cloud, Paddle as a web provider, an embedded checkout inside purchases-js, funnel A/B tests and automatic TLS for custom domains on Cloud.
- FullRevenue AI tools that write to App Store Connect and Google Play.
- Paddle checkout inside purchases-js (Paddle purchases are posted from your backend instead); ad reward callbacks from AppLovin MAX, ironSource and Unity Ads; benchmarks.

Sources: [`prd/SCOPE.md`](https://github.com/fullappio/fullrevenue/blob/main/prd/SCOPE.md) and [`docs/STATUS.md`](https://github.com/fullappio/fullrevenue/blob/main/docs/STATUS.md).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Migrate from RevenueCat](/docs/migrate)
- [SDK changes](/docs/migrate/sdk-changes)
- [Known issues](/docs/help/known-issues)
- [All SDKs](/docs/sdks)
