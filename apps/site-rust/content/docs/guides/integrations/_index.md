+++
title = "Integrations | FullRevenue Docs"
description = "Every entry of RevenueCat's integration catalogue (37) plus BigQuery. Connect a tool with its key, and every purchase, trial, renewal and refund is sent with\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "integrations"
path = "/docs/guides/integrations"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I send purchase events to analytics, attribution and marketing tools, and export my data? {#how-do-i-send-purchase-events-to-analytics-attribution-and-marketing-tools-and-export-my-data}

FullRevenue has every entry of RevenueCat's integration catalogue, 37 in all ([third-party tools](https://www.revenuecat.com/docs/integrations/third-party-integrations), [attribution](https://www.revenuecat.com/docs/integrations/attribution)), plus BigQuery:

- **Core:** [Webhooks](/docs/guides/webhooks), [Scheduled data exports](#scheduled-data-exports), [BigQuery](#bigquery).
- **Analytics:** [Segment](#segment), [Amplitude](#amplitude), [Mixpanel](#mixpanel), [PostHog](#posthog), [Firebase](#firebase), [mParticle](#mparticle), [Statsig](#statsig), [Superwall](#superwall), [TelemetryDeck](#telemetrydeck).
- **Attribution:** [AppsFlyer](#appsflyer), [Adjust](#adjust), [Meta](#meta), [Apple Search Ads](#apple-search-ads), [Appstack](#appstack), [Asapty](#asapty), [Branch](#branch), [Google Tag Manager](#google_tag_manager), [Kochava](#kochava), [Airbridge](#airbridge), [SplitMetrics Acquire](#splitmetrics), [Singular](#singular), [SolarEngine](#solarengine), [Tenjin](#tenjin).
- **Marketing:** [Slack](#slack), [Airship](#airship), [Braze](#braze), [CleverTap](#clevertap), [Customer.io](#customerio), [Discord](#discord), [Intercom](#intercom), [Iterable](#iterable), [OneSignal](#onesignal).
- **Ads:** [Google AdMob](/docs/guides/ads#admob).
- **Support:** [Intercom inbox](/docs/guides/support-integrations#intercom), [Zendesk](/docs/guides/support-integrations#zendesk).

Open **Integrations** in the dashboard, pick the tool, paste its key and click **Connect**. From then on, every event your webhooks would get also goes to that tool: purchases, trials, conversions, renewals, cancellations, refunds, billing issues and more. Event names and reserved attributes match [RevenueCat's integrations](https://www.revenuecat.com/docs/integrations/third-party-integrations/amplitude), so charts and funnels built on `rc_initial_purchase_event` keep working after you switch. Failed sends retry after 5, 10, 20, 40 and 80 minutes, and each integration has a delivery log with the request, the answer and **Retry**.

For your own warehouse, a **scheduled data export** writes CSV or Parquet files of transactions, customers, subscriptions, events and paywall events, with the columns you pick, to Amazon S3, Cloudflare R2, Google Cloud Storage or Azure Blob Storage, or emails download links to members of your project. It runs every 4, 6, 8 or 12 hours, every day or every week.

## How every integration behaves<a class="h-anchor" href="#how-every-integration-behaves" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-every-integration-behaves}
- **Which events:** each integration gets the events webhooks get, filtered by environment (production, sandbox or both), app and event type, the same filters as [webhooks](/docs/guides/webhooks), with one difference: [paywall event types](#paywall-events) in the filter are added to the other events and never narrow it. Events a tool never takes (Slack gets no expirations, Meta no cancellations) are not queued.
- **Trials apart from purchases:** an `INITIAL_PURCHASE` with `period_type` `TRIAL` is sent as a trial start, a `RENEWAL` with `is_trial_conversion` as a trial conversion, and a `CANCELLATION` during a trial as a trial cancellation.
- **Revenue:** US dollars, either what the customer paid (**Gross revenue**) or what is left after the store's commission and taxes (**After store commission and taxes**). Refunds are negative where the tool accepts it.
- **Keys stay secret:** API keys and tokens are encrypted on the server and never shown again; the dashboard shows their last four characters.
- **Retries:** timeouts, rate limits (429) and server errors (5xx) retry on the webhook schedule. Any other 4xx fails at once, because sending the same request again cannot work: fix the setting, then click **Replay failed**.
- **Alert email:** when an integration's last 10 deliveries failed, or more than half of its delivery attempts in the last hour failed (at least 10 attempts), the project's admins get one email with the error and a link to the delivery log. See [alert emails](/docs/guides/alerts#integration-failing).
- **Skipped:** when there is nothing to send, the delivery is marked **skipped** with the reason, for example "The customer has no $adjustId attribute". Attributes set after the purchase count: once the app sends the id, **Retry** sends the event.
- **Test:** **Send test event** sends a `TEST` event to that integration only. Attribution tools need the customer's device ids, so give the app user id of a customer whose attributes include them.

### Event names<a class="h-anchor" href="#event-names" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#event-names}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What happened</th>
<th>Segment, Amplitude, Mixpanel, PostHog, AppsFlyer and most others</th>
<th>Firebase</th>
<th>Meta</th>
</tr>
</thead>
<tbody>
<tr>
<td>Purchase</td>
<td><code>rc_initial_purchase_event</code></td>
<td><code>purchase</code></td>
<td><code>Subscribe</code></td>
</tr>
<tr>
<td>Free trial starts</td>
<td><code>rc_trial_started_event</code></td>
<td><code>rc_trial_start</code></td>
<td><code>StartTrial</code></td>
</tr>
<tr>
<td>Trial converts to paid</td>
<td><code>rc_trial_converted_event</code></td>
<td><code>purchase</code></td>
<td><code>Subscribe</code></td>
</tr>
<tr>
<td>Renewal</td>
<td><code>rc_renewal_event</code></td>
<td><code>purchase</code></td>
<td><code>Subscribe</code></td>
</tr>
<tr>
<td>Trial cancelled</td>
<td><code>rc_trial_cancelled_event</code></td>
<td><code>rc_cancellation</code></td>
<td></td>
</tr>
<tr>
<td>Cancellation or refund</td>
<td><code>rc_cancellation_event</code></td>
<td><code>rc_cancellation</code></td>
<td></td>
</tr>
<tr>
<td>Auto-renew turned back on</td>
<td><code>rc_uncancellation_event</code></td>
<td><code>rc_uncancellation</code></td>
<td></td>
</tr>
<tr>
<td>One-time purchase</td>
<td><code>rc_non_subscription_purchase_event</code></td>
<td><code>purchase</code></td>
<td><code>fb_mobile_purchase</code></td>
</tr>
<tr>
<td>Paused (Google Play)</td>
<td><code>rc_subscription_paused_event</code></td>
<td><code>rc_subscription_paused</code></td>
<td></td>
</tr>
<tr>
<td>Expiration</td>
<td><code>rc_expiration_event</code></td>
<td><code>rc_expiration</code></td>
<td></td>
</tr>
<tr>
<td>Billing issue</td>
<td><code>rc_billing_issue_event</code></td>
<td><code>rc_billing_issue</code></td>
<td></td>
</tr>
<tr>
<td>Product change</td>
<td><code>rc_product_change_event</code></td>
<td><code>rc_product_change</code></td>
<td></td>
</tr>
<tr>
<td>Web purchase redeemed in the app</td>
<td><code>rc_purchase_redeemed</code> (Segment, Amplitude, Mixpanel)</td>
<td></td>
<td></td>
</tr>
<tr>
<td>Funnel viewed</td>
<td><code>fr_funnel_viewed</code> (Segment, Amplitude, Mixpanel, PostHog, AppsFlyer)</td>
<td></td>
<td><code>ViewContent</code></td>
</tr>
<tr>
<td>Funnel step completed</td>
<td><code>fr_funnel_step_completed</code> (Segment, Amplitude, Mixpanel, PostHog, AppsFlyer)</td>
<td></td>
<td><code>FunnelStepCompleted</code>, or <code>Lead</code> for an email step</td>
</tr>
<tr>
<td>Funnel purchase</td>
<td><code>fr_funnel_purchase</code> (Segment, Amplitude, Mixpanel, PostHog, AppsFlyer)</td>
<td></td>
<td><code>Purchase</code></td>
</tr>
</tbody>
</table></div>

The three funnel events come from FullRevenue's web [funnels](/docs/guides/funnels) and are **opt-in**: add `funnel_viewed`, `funnel_step_completed` and `funnel_purchase` to the integration's event types to get them. They carry `funnel_id`, `funnel_name`, `funnel_slug`, `session_id`, `step_id`, `step_type`, `step_index`, `answer`, `product_id` and the page's `utm_*` parameters as event properties. A visitor has no app user id until they pay, unless the funnel URL had `?app_user_id=`. Meta, Google Tag Manager, Branch and AppsFlyer also take them as web events; see [Funnel events to ad networks](#funnel-events-to-ad-networks).

Rename any of them under **Event names** on the integration's page, or with `event_names` in the API. Each event also sets the customer's `rc_subscription_status` (`active`, `trial`, `cancelled`, `cancelled_trial`, `grace_period`, `expired`, `paused` ...) where the tool has profiles.

### Paywall events<a class="h-anchor" href="#paywall-events" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#paywall-events}
Segment, Amplitude, Mixpanel and PostHog can also get what customers do on your paywalls, like RevenueCat's [paywall integrations](https://www.revenuecat.com/docs/tools/paywalls/integrations). The SDK reports these events to FullRevenue, and FullRevenue forwards them. The stock Android SDK sends paywall events to RevenueCat instead, so on Android use the [FullRevenue fork](/docs/sdks/android).

They are **opt-in** per integration. On the integration's page, under **Which events**, tick **Send paywall events**. That turns on RevenueCat's five, and you can change each one. With the API, add the types to `event_types`. Naming paywall types adds them to the other events: purchases keep flowing.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>What happened</th>
<th>Type</th>
<th>Default name</th>
</tr>
</thead>
<tbody>
<tr>
<td>A paywall is shown</td>
<td><code>paywall_impression</code></td>
<td><code>paywall_impression</code></td>
</tr>
<tr>
<td>The customer closes a paywall</td>
<td><code>paywall_close</code></td>
<td><code>paywall_close</code></td>
</tr>
<tr>
<td>The customer dismisses the store's payment sheet</td>
<td><code>paywall_cancel</code></td>
<td><code>paywall_cancel</code></td>
</tr>
<tr>
<td>An exit offer is shown when the customer leaves</td>
<td><code>paywall_exit_offer</code></td>
<td><code>paywall_exit_offer</code></td>
</tr>
<tr>
<td>The customer changes a control (tab, package, button, sheet)</td>
<td><code>paywall_component_interacted</code></td>
<td><code>paywall_component_interacted</code></td>
</tr>
<tr>
<td>The customer starts a purchase from a paywall (FullRevenue only)</td>
<td><code>paywall_purchase_initiated</code></td>
<td><code>paywall_purchase_initiated</code></td>
</tr>
<tr>
<td>A purchase started from a paywall fails (FullRevenue only)</td>
<td><code>paywall_purchase_error</code></td>
<td><code>paywall_purchase_error</code></td>
</tr>
</tbody>
</table></div>

The default names are RevenueCat's. Rename them under **Event names**. The last two are FullRevenue additions: RevenueCat does not forward them.

Each event carries `paywall_id`, `paywall_name`, `paywall_revision`, `offering_id`, `session_id`, `display_mode`, `dark_mode`, `locale`, `environment`, `store`, `app_id`, `app_user_id`, `sdk_version` and the customer's attributes. Depending on the event it also carries the placement, the exit offer (`exit_offer_type`, `exit_offering_id`), the package and product of a purchase, the error, and the control that changed (`component_type`, `component_name`, `component_value`, `origin_package_id`, `destination_package_id`, `origin_product_id`, `destination_product_id` and more). Paywall events carry no revenue, price or transaction, and they do not change `rc_subscription_status`.

Webhooks can get them too, as `PAYWALL_*` types; see [Webhooks](/docs/guides/webhooks).

### Reserved attributes your app sets<a class="h-anchor" href="#reserved-attributes-your-app-sets" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#reserved-attributes-your-app-sets}
Set these with the SDK's attribute calls (`Purchases.shared.attribution.setAppsflyerID(...)`, `setAttributes(["$amplitudeDeviceId": ...])`, `collectDeviceIdentifiers()`). They are the same keys RevenueCat reads.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Attribute</th>
<th>Used by</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>$amplitudeUserId</code>, <code>$amplitudeDeviceId</code></td>
<td>Amplitude's user and device id</td>
</tr>
<tr>
<td><code>$mixpanelDistinctId</code></td>
<td>Mixpanel's <code>distinct_id</code></td>
</tr>
<tr>
<td><code>$posthogUserId</code></td>
<td>PostHog's <code>distinct_id</code></td>
</tr>
<tr>
<td><code>$firebaseAppInstanceId</code></td>
<td>Firebase (required)</td>
</tr>
<tr>
<td><code>$appsflyerId</code>, <code>$appsflyerSharingFilter</code></td>
<td>AppsFlyer (the id is required)</td>
</tr>
<tr>
<td><code>$adjustId</code></td>
<td>Adjust (required)</td>
</tr>
<tr>
<td><code>$fbAnonId</code>, <code>$attConsentStatus</code></td>
<td>Meta</td>
</tr>
<tr>
<td><code>$idfa</code>, <code>$idfv</code>, <code>$gpsAdId</code>, <code>$amazonAdId</code>, <code>$ip</code>, <code>$email</code>, <code>$phoneNumber</code></td>
<td>AppsFlyer, Adjust, Meta (email and phone are SHA-256 hashed for Meta)</td>
</tr>
<tr>
<td><code>$mparticleId</code></td>
<td>mParticle's <code>mpid</code></td>
</tr>
<tr>
<td><code>$telemetryDeckUserId</code>, <code>$telemetryDeckAppId</code></td>
<td>TelemetryDeck (the user id is required)</td>
</tr>
<tr>
<td><code>$appleAdsCampaignId</code>, <code>$appleAdsAdGroupId</code>, <code>$appleAdsKeywordId</code> and the other <code>$appleAds*</code> ids</td>
<td>Set by FullRevenue from the AdServices token; read by Asapty, SplitMetrics Acquire and the Apple Search Ads report</td>
</tr>
<tr>
<td><code>$appstackId</code></td>
<td>Appstack</td>
</tr>
<tr>
<td><code>$branchId</code>, <code>$androidId</code></td>
<td>Branch</td>
</tr>
<tr>
<td><code>$kochavaDeviceId</code></td>
<td>Kochava (required)</td>
</tr>
<tr>
<td><code>$airbridgeDeviceId</code></td>
<td>Airbridge</td>
</tr>
<tr>
<td><code>$singularDeviceId</code>, <code>$limitDataSharing</code></td>
<td>Singular (the device id is required for V2)</td>
</tr>
<tr>
<td><code>$solarEngineDistinctId</code>, <code>$solarEngineAccountId</code>, <code>$solarEngineVisitorId</code></td>
<td>SolarEngine</td>
</tr>
<tr>
<td><code>$tenjinId</code></td>
<td>Tenjin (required)</td>
</tr>
<tr>
<td><code>$airshipChannelId</code></td>
<td>Airship's channel</td>
</tr>
<tr>
<td><code>$brazeAliasName</code>, <code>$brazeAliasLabel</code></td>
<td>Braze's user alias</td>
</tr>
<tr>
<td><code>$clevertapId</code></td>
<td>CleverTap's <code>objectId</code></td>
</tr>
<tr>
<td><code>$customerioId</code></td>
<td>Customer.io's person id</td>
</tr>
<tr>
<td><code>$iterableUserId</code>, <code>$iterableCampaignId</code>, <code>$iterableTemplateId</code></td>
<td>Iterable</td>
</tr>
<tr>
<td><code>$onesignalUserId</code></td>
<td>OneSignal's user</td>
</tr>
</tbody>
</table></div>

## Connect with the API<a class="h-anchor" href="#connect-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#connect-with-the-api}
Every dashboard action is an API call under `/v2/projects/{project_id}/integrations/partners` with a secret key that has `project_configuration:integrations:read_write`. `GET .../integrations/catalog` lists the fields each tool takes, with `api` (`documented`, or `webhook` for the [four webhook partners](#webhook-partners)) and `connection` (`true` for AdMob, Apple Search Ads, the Intercom inbox and Zendesk, which receive no events).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/integrations/partners</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"type":"amplitude","environment":null,"settings":{"api_key":"</span><span style="color:var(--code-punct)">'"$</span><span style="color:var(--code-string)">AMPLITUDE_KEY</span><span style="color:var(--code-punct)">"'</span><span style="color:var(--code-string)">","region":"us"},"event_names":{"initial_purchase":"Subscribed"}}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">integration</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">intg_8f2kq0x1m3zv7a</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">amplitude</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Amplitude</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">enabled</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">environment</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">app_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">event_types</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[],</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">settings</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">region</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">us</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">secrets</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">api_key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">configured</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">hint</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">••••9f3a</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">sandbox_api_key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">configured</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">false</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">hint</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">}},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">event_names</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">initial_purchase</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Subscribed</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">status</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">last_delivered_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">last_error</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">consecutive_failures</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">0</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">failed_deliveries_in_row</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">0</span><span style="color:var(--code-punct)">},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790850000000</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">updated_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1790850000000</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>

- `settings` takes every field of the tool, secrets included. On update, a secret you leave out keeps its saved value and `null` removes it.
- `POST .../partners/{id}` with `{"enabled":false}` pauses it; failed deliveries wait until it is on again.
- `POST .../partners/{id}/test` sends a test event (`{"app_user_id":"user_42"}` to use that customer's attributes).
- `GET .../partners/{id}/deliveries?status=failed` is the delivery log; `POST .../deliveries/{delivery_id}/retry` resends one; `POST .../actions/replay` with `{"status":"failed_and_skipped","since":1790000000000}` resends many.

The full reference is in the [API reference](/docs/api/extensions).

## Slack<a class="h-anchor" href="#slack" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#slack}
1. In Slack, create an app, turn on **Incoming Webhooks**, and add a webhook to the channel you want ([Slack's guide](https://api.slack.com/messaging/webhooks)).
2. In FullRevenue, open **Integrations → Slack**, paste the webhook URL and click **Connect Slack**.

Each purchase, trial start, trial conversion and cancellation, renewal, cancellation, refund, one-time purchase, billing issue and product change posts one message with the customer (linked to their page in the dashboard), the product, the revenue, the store and the country. Sandbox events are labelled; set **Environment** to **Production** to leave them out.

## Segment<a class="h-anchor" href="#segment" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#segment}
1. In Segment, add an **HTTP API** source and copy its write key.
2. In FullRevenue, open **Integrations → Segment**, paste the write key, pick the region (US or EU) and click **Connect Segment**.

Each event is a `track` call (`event` is the event name, `properties` has revenue, currency, product, store, entitlements, dates, transaction ids, the customer's ids and attributes) plus an `identify` call with `rc_subscription_status`. `messageId` is the event id, so Segment drops duplicates. `context.environment` is `production` or `sandbox`. Turn on **Send anonymous app user ids as anonymousId** to send `$RCAnonymousID:` customers as `anonymousId`.

## Amplitude<a class="h-anchor" href="#amplitude" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#amplitude}
1. In Amplitude, copy the project's API key (and, for sandbox events, the key of a second project).
2. In FullRevenue, open **Integrations → Amplitude**, paste the key(s), pick US or EU and click **Connect Amplitude**.

Events go through Amplitude's [HTTP V2 API](https://amplitude.com/docs/apis/analytics/http-v2) with `insert_id` = the event id. The user is `$amplitudeUserId` and `$amplitudeDeviceId` when your app set them, otherwise the app user id. Money events carry `revenue`, `price`, `quantity`, `productId` and `revenueType` (`purchase`, `renewal` or `refund`), so they show in Amplitude's revenue charts. Without a sandbox key, sandbox events are skipped.

## Mixpanel<a class="h-anchor" href="#mixpanel" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#mixpanel}
1. In Mixpanel, copy the project token from **Project settings** (and a second project's token for sandbox events). Optionally copy the **API secret** too.
2. In FullRevenue, open **Integrations → Mixpanel**, paste them, pick the data residency (US, EU or India) and click **Connect Mixpanel**.

Each event is tracked with `distinct_id` = `$mixpanelDistinctId` or the app user id, and `$insert_id` from the event id. The profile gets `rc_subscription_status` and, for money, an entry in `$transactions` so Mixpanel's revenue reports work. With the API secret, events go through `/import`, which accepts events of any age (needed to replay old events); without it, Mixpanel only accepts events from the last 5 days.

## PostHog<a class="h-anchor" href="#posthog" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#posthog}
1. In PostHog, copy the **Project API key** (`phc_...`), and a second project's key for sandbox events.
2. In FullRevenue, open **Integrations → PostHog**, paste the key(s), pick US, EU or **Self-hosted** (then enter your PostHog URL) and click **Connect PostHog**.

Events go to PostHog's capture endpoint with `distinct_id` = `$posthogUserId` or the app user id, and `uuid` = the event id so PostHog drops duplicates. `rc_subscription_status` is set on the person.

## Firebase<a class="h-anchor" href="#firebase" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#firebase}
1. In Firebase, open **Google Analytics → Admin → Data streams**, pick the iOS or Android app stream, copy its **Firebase App ID** and create a **Measurement Protocol API secret**.
2. In your app, set `$firebaseAppInstanceId` to Firebase Analytics' app instance id: `Purchases.shared.attribution.setFirebaseAppInstanceID(Analytics.appInstanceID())`.
3. In FullRevenue, open **Integrations → Firebase**, enter the app ID and secret for iOS, Android or both, and click **Connect Firebase**.

Purchases, trial conversions, renewals and one-time purchases arrive as GA's `purchase` event (with `value`, `currency`, `items`, `is_renewal` and `is_trial_conversion`), the rest as `rc_*` events, through the [Measurement Protocol](https://developers.google.com/analytics/devguides/collection/protocol/ga4). Choose whether `value` is in US dollars or the customer's currency. Sandbox events are sent with `environment: SANDBOX`. Google accepts every Measurement Protocol request without checking it, so a wrong app ID or secret still shows as delivered: check GA's Realtime report after the test event.

## BigQuery<a class="h-anchor" href="#bigquery" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#bigquery}
1. In Google Cloud, create a service account with the **BigQuery Data Editor** role on a dataset, and download its JSON key.
2. In FullRevenue, open **Integrations → BigQuery**, paste the JSON key, enter the dataset (and the table, default `fullrevenue_events`) and click **Connect BigQuery**.

Every event, sandbox included, is streamed into the table as one row with `insertId` = the event id. If the table does not exist, FullRevenue creates it, partitioned by day on `event_timestamp`, with these columns: `id`, `type`, `event_timestamp`, `app_user_id`, `original_app_user_id`, `aliases`, `app_id`, `environment`, `store`, `product_id`, `new_product_id`, `period_type`, `purchased_at`, `expiration_at`, `entitlement_ids`, `presented_offering_id`, `transaction_id`, `original_transaction_id`, `country_code`, `currency`, `price_in_purchased_currency`, `price_usd`, `revenue_usd`, `is_trial_conversion`, `cancel_reason`, `expiration_reason` and `payload` (the whole event as JSON).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">SQL</span><button type="button" class="copy" aria-label="Copy SQL code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="sql"><code><span class="line"><span style="color:var(--code-keyword)">SELECT</span><span style="color:var(--code-keyword)"> DATE</span><span style="color:var(--code-fg)">(event_timestamp) </span><span style="color:var(--code-keyword)">AS</span><span style="color:var(--code-keyword)"> day</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">SUM</span><span style="color:var(--code-fg)">(revenue_usd) </span><span style="color:var(--code-keyword)">AS</span><span style="color:var(--code-fg)"> revenue</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">FROM</span><span style="color:var(--code-punct)"> `</span><span style="color:var(--code-string)">my-project.revenue.fullrevenue_events</span><span style="color:var(--code-punct)">`</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">WHERE</span><span style="color:var(--code-fg)"> environment </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">PRODUCTION</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-keyword)"> AND</span><span style="color:var(--code-keyword)"> type</span><span style="color:var(--code-keyword)"> IN</span><span style="color:var(--code-fg)"> (</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">INITIAL_PURCHASE</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">RENEWAL</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">NON_RENEWING_PURCHASE</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">CANCELLATION</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">GROUP BY</span><span style="color:var(--code-keyword)"> day</span><span style="color:var(--code-keyword)"> ORDER BY</span><span style="color:var(--code-keyword)"> day</span><span style="color:var(--code-keyword)"> DESC</span><span style="color:var(--code-fg)">;</span></span></code></pre></div>

## AppsFlyer<a class="h-anchor" href="#appsflyer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#appsflyer}
1. In AppsFlyer, copy the **dev key** (or an S2S token) and your app IDs (`id123456789` for iOS, the package name for Android).
2. In your app, set `$appsflyerId` to the AppsFlyer SDK's id and call `collectDeviceIdentifiers()`, before the first purchase.
3. In FullRevenue, open **Integrations → AppsFlyer**, enter the key and app IDs (tick **The key is an S2S token** if it is one) and click **Connect AppsFlyer**.

App Store and Play events go through AppsFlyer's server-to-server API with `eventValue` holding `af_revenue`, `af_price`, `af_content_id`, `renewal`, `af_currency` (`USD`) and `af_order_id` (the store transaction id). Refunds carry negative revenue. Events of customers without `$appsflyerId` are skipped. Sandbox events need the **Sandbox developer key**. Turn off purchase tracking in the AppsFlyer SDK so purchases are not counted twice.

### Web store purchases<a class="h-anchor" href="#web-store-purchases" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#web-store-purchases}
Purchases from Stripe, Web Billing and Paddle can go to AppsFlyer's web APIs. Set up the one your AppsFlyer account uses:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>AppsFlyer web solution</th>
<th>Fields in FullRevenue</th>
<th>Stores</th>
</tr>
</thead>
<tbody>
<tr>
<td>Web Performance Measurement (current)</td>
<td><strong>Web SDK ID</strong> (the web app's ID in My Apps, a domain or a UUID) and <strong>Web S2S API token</strong> (Security center → AppsFlyer API tokens)</td>
<td>Stripe, Web Billing, Paddle</td>
</tr>
<tr>
<td>People-Based Attribution (PBA, being retired)</td>
<td><strong>Web (PBA) bundle ID</strong> (the UUID in the address of the brand bundle's PBA settings page) and <strong>Web (PBA) dev key</strong></td>
<td>Stripe only</td>
</tr>
</tbody>
</table></div>

When both are set, the Web S2S API is used.

**Web store event routing** decides which API gets a web purchase:
- **Mobile S2S** (the default): when the customer has an `$appsflyerId`, the purchase goes to the app they last used (its iOS or Android app ID, through the mobile API), so it is credited to the app install. Customers without one go to the web API.
- **Web S2S**: every web purchase goes to the web API, even when the customer has an `$appsflyerId`.

A web purchase is never sent through both APIs. When no web API is set up (or PBA is set up and the purchase is not from Stripe), the purchase falls back to the mobile API; with no `$appsflyerId` either, it is skipped with the reason in the delivery log. App Store and Play purchases always use the mobile API.

What the web APIs get:
- **Web S2S:** `POST https://events.appsflyer.com/v2.0/s2s/inapps/app/web/{Web SDK ID}` with `Authorization: Bearer <token>`. The body has `user_id.customer_user_id` (the app user id), `event_name`, `event_revenue` in US dollars (following **Sales reporting**), `event_revenue_currency: USD`, `event_value` with `af_content_id`, `renewal`, `store` and `af_order_id`, `customer_dedup_id` (the FullRevenue event id), `timestamp` in milliseconds and `ip` from `$ip`.
- **PBA:** `POST https://webs2s.appsflyer.com/v1/{bundle ID}/event` ([AppsFlyer's reference](https://dev.appsflyer.com/hc/reference/web-s2s-api-event-post)) with the dev key in the body as `webDevKey`, `customerUserId`, `eventType: EVENT`, `eventName`, `eventRevenue`, `eventRevenueCurrency: USD`, `eventValue` (the same fields as the mobile API), `timestamp` and `ip`.

AppsFlyer's web APIs have no sandbox, so sandbox web purchases (Stripe test mode, Web Billing sandbox) use only the mobile API, with the **Sandbox developer key**, for customers with an `$appsflyerId`.

**Web funnels (optional):** to send [funnel events](#funnel-events-to-ad-networks), enter the **Web SDK ID** and **Web S2S API token** too. Funnel events then go through the Web S2S API as `fr_funnel_viewed`, `fr_funnel_step_completed` and `fr_funnel_purchase`, with the visitor's app user id as `customer_user_id` (set the same id as the customer user id in AppsFlyer's web SDK). The funnel purchase carries `event_revenue` in US dollars; `event_value` has the funnel, step, `utm_*` parameters and ad click ids. Sandbox funnel events are not sent to AppsFlyer. The Stripe purchase behind a funnel purchase is also sent as a web store purchase (`rc_initial_purchase_event`) with the same revenue, so count revenue from one of the two events in AppsFlyer.

## Adjust<a class="h-anchor" href="#adjust" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#adjust}
1. In Adjust, copy each app's **app token** and create one **event token** per step you want (purchase, trial started, renewal ...).
2. In your app, set `$adjustId` to the Adjust SDK's `adid` and call `collectDeviceIdentifiers()`.
3. In FullRevenue, open **Integrations → Adjust**, enter the app tokens and the event tokens, plus the **S2S auth token** if S2S security is on in Adjust, and click **Connect Adjust**.

Events go to Adjust's S2S endpoint with the customer's `adid`, device ids and `environment` (`production` or `sandbox`). Adjust rejects amounts below 0.001, so trials and refunds are sent without revenue. Steps without an event token, and customers without `$adjustId`, are skipped.

## Meta<a class="h-anchor" href="#meta" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#meta}
Choose the **Integration type**: the **Conversions API** (recommended) or the older **App Events API**. Both send the same events: trial starts as `StartTrial`; purchases, conversions and renewals as `Subscribe`; one-time purchases as `fb_mobile_purchase`. Rename any of them under **Event names**. Meta takes no negative revenue, so refunds are not sent. When the customer has `$ip`, the request carries it as `X-Forwarded-For`. Turn off automatic purchase logging in the Meta SDK to avoid counting purchases twice.

In your app, call `collectDeviceIdentifiers()` and set `$fbAnonId` with the Meta SDK's anonymous id. Set `$email` and `$phoneNumber` when you can: they are sent SHA-256 hashed and improve matching.

### Conversions API<a class="h-anchor" href="#conversions-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#conversions-api}
1. In Meta Events Manager, open the dataset linked to your app, copy the **Dataset ID** and generate a **Conversions API access token**.
2. In FullRevenue, open **Integrations → Meta Ads**, keep **Conversions API**, enter the dataset ID and token and click **Connect Meta Ads**. A **Test event code** sends events to Events Manager's Test Events tab.

Events go through the [Conversions API for app events](https://developers.facebook.com/docs/marketing-api/conversions-api/app-events) with `action_source: app`. Meta matches on `$fbAnonId` or the advertising id; the app user id is sent hashed as `external_id`. On iOS, events are sent only when `$attConsentStatus` is `authorized`, unless you turn on **Send iOS events without ATT consent**. Test events are sent only with a test event code.

### App Events API<a class="h-anchor" href="#app-events-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#app-events-api}
1. In Meta's app dashboard, copy the **App ID** and, under App settings → Advanced, the **Client token**.
2. In FullRevenue, open **Integrations → Meta Ads**, pick **App Events API**, enter the app ID and client token (and a **Sandbox app ID** and **Sandbox client token** for sandbox events), and click **Connect Meta Ads**.

Events go to `POST https://graph.facebook.com/v21.0/{app id}/activities` as `CUSTOM_APP_EVENTS` with the client token, the app user id, `advertiser_id` (a real IDFA, Google or Amazon advertising id) or, without one, `anon_id` (`$fbAnonId`), the event in `custom_events` (product, US dollar value, order id, time), hashed email and phone in `ud`, and the app and device details in `extinfo`. App Store customers need `$fbAnonId` or `$idfa`, and `$attConsentStatus` = `authorized`, with no override. Play customers need `$fbAnonId` or `$gpsAdId`.

The App Events API has no test mode, so a test event would count as a real conversion. Test events are therefore sent only to the sandbox app: set **Environment** to **Sandbox** and send the test event with an app user id whose attributes include the ids above. Web [funnel events](#funnel-events-to-ad-networks) are website events, which only the Conversions API takes: with the App Events API they are skipped.

## Funnel events to ad networks<a class="h-anchor" href="#funnel-events-to-ad-networks" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#funnel-events-to-ad-networks}
Meta, Google Tag Manager, Branch and AppsFlyer can count your web [funnels](/docs/guides/funnels) as **website events**, so ad campaigns that send people to a funnel learn which clicks led to sign-ups and purchases. Like for analytics tools, funnel events are opt-in: add `funnel_viewed`, `funnel_step_completed` and `funnel_purchase` to the integration's event types.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th></th>
<th>Funnel viewed</th>
<th>Step completed</th>
<th>Email step completed</th>
<th>Funnel purchase</th>
</tr>
</thead>
<tbody>
<tr>
<td><a href="#meta">Meta</a></td>
<td><code>ViewContent</code></td>
<td><code>FunnelStepCompleted</code></td>
<td><code>Lead</code></td>
<td><code>Purchase</code> with the US dollar value</td>
</tr>
<tr>
<td><a href="#google_tag_manager">Google Tag Manager</a></td>
<td><code>page_view</code></td>
<td><code>fr_funnel_step_completed</code></td>
<td><code>generate_lead</code></td>
<td><code>purchase</code> with the US dollar value</td>
</tr>
<tr>
<td><a href="#branch">Branch</a></td>
<td><code>VIEW_ITEM</code></td>
<td><code>fr_funnel_step_completed</code></td>
<td><code>COMPLETE_REGISTRATION</code></td>
<td><code>PURCHASE</code> with the US dollar revenue</td>
</tr>
<tr>
<td><a href="#appsflyer">AppsFlyer</a></td>
<td><code>fr_funnel_viewed</code></td>
<td><code>fr_funnel_step_completed</code></td>
<td><code>fr_funnel_step_completed</code></td>
<td><code>fr_funnel_purchase</code> with <code>event_revenue</code></td>
</tr>
</tbody>
</table></div>

Renaming a step under **Event names** replaces these names, including `Lead`, `generate_lead` and `COMPLETE_REGISTRATION`.

**What each network gets:**
- **Meta:** website events (`action_source: website`) through the [Conversions API](https://developers.facebook.com/docs/marketing-api/conversions-api/parameters), with `event_source_url` (the funnel page), `client_user_agent`, `client_ip_address`, `fbc` built from the landing URL's `fbclid`, and `external_id` (the SHA-256 of the visitor's app user id). Meta requires the user agent and page URL for website events, so events without them are skipped. A web purchase also arrives as `INITIAL_PURCHASE` from the Stripe store, which Meta's app events skip for lack of a device id, so a funnel purchase is counted once.
- **Google Tag Manager:** GA4 events whose `page_location` is the funnel page with its `utm_*` parameters and `gclid`, `gbraid` or `wbraid`, so GA4 and Google Ads attribute the visit as they would a browser hit.
- **Branch:** web events with the visitor's app user id as `developer_identity`, and the browser's `user_agent`, `ip` and page (`http_origin`), as Branch asks for web events sent from a server ([Events API](https://help.branch.io/apidocs/events-api)).
- **AppsFlyer:** the Web S2S API, with its own settings; see [AppsFlyer](#appsflyer).

Sandbox funnel events follow each network's sandbox setting (Meta's sandbox dataset, Google Tag Manager's sandbox measurement ID, Branch's sandbox key); AppsFlyer skips them. Adjust, Kochava, Singular, Tenjin and Airbridge never get funnel events, because they match people by mobile device ids, which a web visitor does not have.

**What FullRevenue records for this.** While at least one enabled integration (not a webhook) has a funnel event type in its filter, each funnel event also stores the page address (`page_url`). The visitor's IP address (`client_ip`) and browser user agent (`client_user_agent`) are stored only while that integration is Meta or Branch, the two that match visitors with them, and are deleted after 7 days. Checkout and purchase events take them from the visit's first page view, with its `utm_*` parameters and ad click ids. Without such an integration, no visitor IP address is stored. A visitor whose browser sends Global Privacy Control (`Sec-GPC: 1`) is not shared: their events carry no IP address, user agent, page address or click ids. Partners on the webhook adapter never get the IP address or user agent. Every funnel event carries the ad click ids from the landing URL (`click_ids`: `fbclid`, `gclid`, `gbraid`, `wbraid`, `ttclid`, `msclkid`), and `FUNNEL_PURCHASE` carries `revenue_usd` and `currency`. Visits that started before you turned funnel events on have no browser details, so Meta skips them. Mention the IP address and ad click ids in your privacy policy.

<a id="webhook-partners"></a>

## Superwall, Appstack, SplitMetrics Acquire and SolarEngine take a webhook<a class="h-anchor" href="#superwall-appstack-splitmetrics-acquire-and-solarengine-take-a-webhook" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#superwall-appstack-splitmetrics-acquire-and-solarengine-take-a-webhook}
These four partners publish no API for subscription events. They ask RevenueCat customers for a webhook instead, so FullRevenue sends them exactly what a [webhook](/docs/guides/webhooks) gets: RevenueCat's webhook body, `{"api_version":"1.0","event":{...}}`, POSTed as JSON to the URL the partner gives you, with the **Authorization header value** you enter.
- Every event type is sent except experiment enrollments.
- Sandbox events carry `environment: SANDBOX` and are sent when the integration's **Environment** includes sandbox.
- Their catalogue cards say **Via webhook**.
- The URL is checked when you save (https only on FullRevenue Cloud) and again before each send.

## mParticle<a class="h-anchor" href="#mparticle" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#mparticle}
1. In mParticle, open **Setup → Inputs → Feeds**, add a **Custom Feed** (server-to-server) and copy its key and secret.
2. In FullRevenue, open **Integrations → mParticle**, enter the **Server-to-server key** and **Server-to-server secret**, pick the **Data center** (US1, US2, EU1 or AU1; default US1) and click **Connect mParticle**.

Each event is one batch to mParticle's [Events API](https://docs.mparticle.com/developers/apis/http/). Money events are commerce events with a `purchase` action, refunds a `refund` action; the rest are custom events named like RevenueCat's mParticle events (`initial_purchase`, `renewal` ...). The user is `$mparticleId` as `mpid` when your app set it, with the app user id as `customer_id`, `$email`, and `$idfa`, `$idfv`, `$gpsAdId` and `$ip` as device info. `source_message_id` is the event id, so mParticle drops a repeat. Sandbox events go to the same feed with `environment: development`.

## Statsig<a class="h-anchor" href="#statsig" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#statsig}
1. In Statsig, open **Settings → Keys & Environments** and copy the **Server Secret Key** (`secret-…`).
2. In FullRevenue, open **Integrations → Statsig**, paste it as **Server secret key** and click **Connect Statsig**.

Each event is a custom event through Statsig's [log_event API](https://docs.statsig.com/api-reference/events/log-custom-events), with `value` = the revenue (negative for refunds) and the product, store and transaction ids in `metadata`. `userID` is the app user id, so it must match the user id your app gives the Statsig SDK. Sandbox events are sent with the `development` environment tier, which Statsig keeps out of production metrics.

## Superwall<a class="h-anchor" href="#superwall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#superwall}
Superwall publishes no event API: FullRevenue sends RevenueCat's webhook body to the URL Superwall gives you (see [webhook partners](#webhook-partners)).
1. In Superwall, **Settings → Revenue Tracking → RevenueCat** shows an integration token, not a URL ([Superwall's guide](https://superwall.com/docs/overview-settings-revenue-tracking)). Ask Superwall support for the URL that receives RevenueCat webhooks.
2. In FullRevenue, open **Integrations → Superwall**, enter the **Superwall webhook URL** and, if Superwall asks for it, the token as **Authorization header value**, then click **Connect Superwall**.

The Superwall SDK reads the same app user id, which travels in the body as `app_user_id`, `original_app_user_id` and `aliases`.

## TelemetryDeck<a class="h-anchor" href="#telemetrydeck" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#telemetrydeck}
1. In TelemetryDeck, copy the app's **App ID** from its settings (and your **Namespace**, if TelemetryDeck gave you one).
2. In your app, set `$telemetryDeckUserId` to the TelemetryDeck SDK's hashed user id, and optionally `$telemetryDeckAppId`.
3. In FullRevenue, open **Integrations → TelemetryDeck**, enter the **App ID** (used for customers without `$telemetryDeckAppId`) and **Namespace**, and click **Connect TelemetryDeck**.

Each event is one signal through TelemetryDeck's [ingest API v2](https://telemetrydeck.com/docs/ingest/v2), named with RevenueCat's event names, with `floatValue` = the revenue (negative for refunds) and the event's fields as `RevenueCat.event.*` parameters. Customers without `$telemetryDeckUserId` are skipped, because FullRevenue cannot recreate TelemetryDeck's hash. Sandbox events are sent with `isTestMode: true`.

## Apple Search Ads<a class="h-anchor" href="#apple-search-ads" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#apple-search-ads}
Attribution needs no setup. When your app calls `enableAdServicesAttributionTokenCollection()` (iOS), FullRevenue resolves the AdServices token with Apple and stores the campaign on the customer as `$appleAdsCampaignId`, `$appleAdsAdGroupId`, `$appleAdsKeywordId` and the other `$appleAds*` attributes. Asapty, SplitMetrics Acquire and every tool that reads attributes get them from there.

**Revenue by campaign:** open **Integrations → Apple Search Ads**. The report lists, for customers first seen in the last 28 or 90 days or 12 months, each campaign's customers, paying customers, revenue to date and revenue per customer (production purchases, US dollars, refunds negative). The API is `GET /v2/projects/{project_id}/ads/apple_search_ads/report?range=90d`.

**Campaign names (optional):** Apple's attribution API returns campaign ids, not names. To see names, add an Apple Search Ads API user:
1. In Apple Search Ads, invite an API user (a read-only role is enough). Generate a P-256 key pair (`openssl ecparam -genkey -name prime256v1 -noout -out private-key.pem`, then `openssl ec -in private-key.pem -pubout -out public-key.pem`) and upload the public key on the user's **API** tab ([Apple's guide](https://developer.apple.com/documentation/apple_search_ads/implementing_oauth_for_the_apple_search_ads_api)).
2. In FullRevenue, enter the **Organization ID** (Apple Search Ads › Account settings), **Client ID**, **Team ID** and **Key ID** from the API tab, and paste `private-key.pem` as **Private key (PEM)**. Click **Connect Apple Search Ads**.
3. Click **Load campaign names**. FullRevenue signs in to Apple's Campaign Management API v5 and loads the names of up to 200 campaigns and their ad groups.

Loaded names also appear on **Analytics > Attribution**, in chart segments and filters, and in Customers filters (see [Attribution](/docs/guides/attribution)).

## Appstack<a class="h-anchor" href="#appstack" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#appstack}
Appstack publishes no event API: FullRevenue sends RevenueCat's webhook body to Appstack's URL ([how Appstack connects to RevenueCat](https://www.revenuecat.com/docs/integrations/attribution/appstack)).
1. In Appstack, open **Integrations → RevenueCat** and copy the **Webhook URL** and the **Authorization Header**.
2. In FullRevenue, open **Integrations → Appstack**, paste them as **Appstack webhook URL** and **Authorization header value**, and click **Connect Appstack**.

Appstack matches customers on `$appstackId` (the Appstack SDK's id), which travels in the body's `subscriber_attributes`; set it from your app.

## Asapty<a class="h-anchor" href="#asapty" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#asapty}
1. In Asapty, copy your **Asapty ID** from **Settings → General**.
2. In FullRevenue, open **Integrations → Asapty**, enter it and click **Connect Asapty**.

Each event is the request RevenueCat [documents for Asapty](https://www.revenuecat.com/docs/integrations/attribution/reference/asapty), with the customer's Apple Search Ads campaign, ad group, keyword and ad ids (see [Apple Search Ads](#apple-search-ads)) and revenue as a two-decimal string. Event names are `initial_purchase_event`, `renewal_event` and so on. Customers without `$appleAdsCampaignId` are skipped. Asapty takes production events only, so sandbox events are skipped, and refunds go with revenue 0.00.

## Branch<a class="h-anchor" href="#branch" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#branch}
1. In Branch, open **Account Settings → Profile** and copy the live **Branch Key** (`key_live_…`), and the test key (`key_test_…`) for sandbox events.
2. In your app, call `collectDeviceIdentifiers()` so FullRevenue has `$idfa` or `$idfv` (iOS) and `$gpsAdId` or `$androidId` (Android).
3. In FullRevenue, open **Integrations → Branch**, enter the **Branch key** and **Sandbox Branch key**, and click **Connect Branch**.

Events go through Branch's [v2 Events API](https://help.branch.io/apidocs/events-api): trial starts as `START_TRIAL`, purchases, conversions and renewals as `SUBSCRIBE`, one-time purchases as `PURCHASE`, with the revenue and the product; other events as custom events with RevenueCat's names. `developer_identity` is `$branchId` or the app user id. Customers without a device id are skipped. Without the sandbox key, sandbox events are not sent. Branch takes no negative revenue, so refunds carry none.

<a id="google_tag_manager"></a>

## Google Tag Manager<a class="h-anchor" href="#google-tag-manager" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-tag-manager}
Events go to your **server-side** Tag Manager container in the GA4 Measurement Protocol format, as [Google documents for server containers](https://developers.google.com/tag-platform/tag-manager/server-side/send-data). The container's tags send them on to GA4, Google Ads or anything else.
1. In Tag Manager, open the server container, **Admin → Container Settings → Server container URLs**, and copy the URL. Add a **Measurement Protocol (GA4)** client on the path `/mp/collect`.
2. In GA4, copy the data stream's **Measurement ID** (`G-…`), and a second stream's for sandbox events. A **Measurement Protocol API secret** is optional.
3. In FullRevenue, open **Integrations → Google Tag Manager**, enter the **Server container URL**, **Measurement ID**, **Measurement Protocol API secret**, **Sandbox measurement ID** and **Sandbox API secret**, and click **Connect Google Tag Manager**.

Purchases, conversions, renewals and one-time purchases arrive as GA4's `purchase` event (`value`, `transaction_id`, `items`), the rest with RevenueCat's names. `client_id` and `user_id` are the app user id, and `event_id` is the event id for deduplication in your tags. Without a sandbox measurement ID, sandbox events are not sent. Refunds carry no value.

## Kochava<a class="h-anchor" href="#kochava" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#kochava}
1. In Kochava, copy each app's **App GUID** from its **Edit App** page, and the GUIDs of Kochava test apps for sandbox events.
2. In your app, set `$kochavaDeviceId` to the Kochava SDK's device id and call `collectDeviceIdentifiers()`.
3. In FullRevenue, open **Integrations → Kochava**, enter the **iOS app GUID**, **Android app GUID**, **iOS test app GUID** and **Android test app GUID**, and click **Connect Kochava**.

Events are Kochava [post-install events](https://support.kochava.com/server-to-server-integration/post-install-event-setup): trial starts as `Start Trial`, purchases, conversions and renewals as `Subscribe`, one-time purchases as `Purchase`, other events with RevenueCat's names, and the revenue as `sum` (negative for refunds). Customers without `$kochavaDeviceId`, or without `$idfa`/`$idfv` (iOS) or `$gpsAdId`/`$androidId` (Android), are skipped. Sandbox events go only to the test app GUIDs. Apps with Kochava's strict authentication turned on are not supported, because Kochava does not publish its header for this endpoint.

## Airbridge<a class="h-anchor" href="#airbridge" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#airbridge}
1. In Airbridge, note the app's name (its subdomain in your workspace) and copy the server-to-server **API token** from **Settings → Tokens**.
2. In your app, set `$airbridgeDeviceId` to the Airbridge SDK's device id.
3. In FullRevenue, open **Integrations → Airbridge**, enter the **App name** and **API token** (and a second app's **Sandbox app name** and **Sandbox API token** for sandbox events), and click **Connect Airbridge**.

Events go through Airbridge's [server-to-server event API](https://help.airbridge.io/en/references/s2s-event/send-in-app-events) as Airbridge's standard events (`airbridge.startTrial`, `airbridge.subscribe`, `airbridge.ecommerce.order.completed`, `airbridge.unsubscribe`), others with RevenueCat's names. `externalUserID` is the app user id; `$airbridgeDeviceId`, `$idfa`, `$idfv` and `$gpsAdId` are the device. `eventUUID` is the event id, so Airbridge drops a repeat. Airbridge drops events older than 24 hours, so FullRevenue skips them (a replay of old events sends nothing). Without the sandbox app name, sandbox events are not sent. Refunds carry no value.

<a id="splitmetrics"></a>

## SplitMetrics Acquire<a class="h-anchor" href="#splitmetrics-acquire" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#splitmetrics-acquire}
SplitMetrics Acquire publishes no event API: FullRevenue sends RevenueCat's webhook body to the URL SplitMetrics gives you (see [webhook partners](#webhook-partners)).
1. SplitMetrics Acquire shows a Client ID for RevenueCat, not a URL ([SplitMetrics' guide](https://help.splitmetrics.com/en/articles/5817211-how-to-link-revenuecat-partner-integration)). Ask SplitMetrics support for the URL that receives RevenueCat webhooks for your Client ID.
2. In FullRevenue, open **Integrations → SplitMetrics Acquire**, enter the **SplitMetrics Acquire webhook URL** (and an **Authorization header value** if SplitMetrics gives you one), and click **Connect SplitMetrics Acquire**.

SplitMetrics matches on the Apple Search Ads attributes in the body's `subscriber_attributes` (see [Apple Search Ads](#apple-search-ads)).

## Singular<a class="h-anchor" href="#singular" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#singular}
1. In Singular, open **Developer Tools → SDK Keys** and copy the **SDK Key** (and a sandbox key, if you use one).
2. In your app, set `$singularDeviceId` to the Singular SDK's device id (for the V2 endpoint), or call `collectDeviceIdentifiers()` (for V1).
3. In FullRevenue, open **Integrations → Singular**, enter the **SDK key** and **Sandbox SDK key**, pick the **Event endpoint** and click **Connect Singular**. Singular accounts created from July 15, 2026 must use **V2**.

Events go through Singular's [server-to-server EVENT endpoint](https://support.singular.net/hc/en-us/articles/31496864868635) with the parameters RevenueCat [documents for Singular](https://www.revenuecat.com/docs/integrations/attribution/reference/singular), RevenueCat's event names and the revenue as `amt` (negative for refunds). V2 matches on `$singularDeviceId`, V1 on the advertising ids; customers without them are skipped. Without the sandbox key, sandbox events are not sent.

## SolarEngine<a class="h-anchor" href="#solarengine" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#solarengine}
SolarEngine publishes no event API: FullRevenue sends RevenueCat's webhook body to the URL SolarEngine gives you (see [webhook partners](#webhook-partners)). RevenueCat's own [SolarEngine page](https://www.revenuecat.com/docs/integrations/attribution/reference/solarengine) names the hosts and a signature but not the full request, which is not enough to build it.
1. Ask SolarEngine support for the URL that receives RevenueCat webhooks for your app.
2. In your app, set `$solarEngineDistinctId`, `$solarEngineAccountId` and `$solarEngineVisitorId` from the SolarEngine SDK.
3. In FullRevenue, open **Integrations → SolarEngine**, enter the **SolarEngine webhook URL** (and an **Authorization header value** if SolarEngine gives you one), and click **Connect SolarEngine**.

It sends production events by default, because SolarEngine documents no sandbox handling.

## Tenjin<a class="h-anchor" href="#tenjin" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#tenjin}
1. In Tenjin, open **Configure → Apps**, pick each app and copy its **SDK key**.
2. In your app, set `$tenjinId` to the Tenjin SDK's analytics installation id and call `collectDeviceIdentifiers()`.
3. In FullRevenue, open **Integrations → Tenjin**, enter the **iOS SDK key** and **Android SDK key** (Amazon purchases use the Android key), and click **Connect Tenjin**.

Purchases, conversions, renewals and one-time purchases go to Tenjin's [server-to-server purchase endpoint](https://tenjin.com/docs/server-to-server-s2s-setup/) with the price; other events go as events with RevenueCat's names. Customers without `$tenjinId` are skipped. Tenjin keeps no separate sandbox data, so sandbox events are skipped, and refunds go as an event without money.

## Airship<a class="h-anchor" href="#airship" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#airship}
1. In Airship, copy the project's **App key** and create a **Bearer token** with the Events role (and Attributes, if you set the status attribute) under **Settings → Tokens**. Use a second project's key and token for sandbox events.
2. To set the subscription status on users, create a text attribute named `rc_subscription_status` in Airship.
3. In FullRevenue, open **Integrations → Airship**, enter the **App key**, **Bearer token** and **Cloud site** (US or EU), the **Sandbox app key** and **Sandbox bearer token**, tick **Set the rc_subscription_status attribute** if you created it, and click **Connect Airship**.

Each event is an Airship [custom event](https://www.airship.com/docs/developer/rest-api/ua/operations/custom-events/) with a lower-case name, on the device's channel (`$airshipChannelId`) or else on the named user (the app user id). Anonymous app user ids are never named users, so their events are skipped without a channel. Airship does not deduplicate, so a replayed event is recorded again.

## Braze<a class="h-anchor" href="#braze" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#braze}
1. In Braze, copy your instance's **REST endpoint** from **Settings → APIs and Identifiers** and create a **REST API key** with the `users.track` permission (and a second workspace's key for sandbox events).
2. In FullRevenue, open **Integrations → Braze**, pick the **REST endpoint**, enter the **REST API key** and **Sandbox REST API key**, optionally an **App identifier**, pick how **Revenue** is sent and click **Connect Braze**.

Each event is one [`/users/track`](https://www.braze.com/docs/api/endpoints/user_data/post_user_track) request with a custom event, the `rc_subscription_status` attribute and, for money, either an `ecommerce.order_placed` event (**eCommerce order placed events**) or a purchase object (**Legacy purchase objects**). The user is the alias `$brazeAliasName` + `$brazeAliasLabel` when both are set, else the app user id as `external_id`. Refunds are not sent as negative purchases. A replayed event is recorded again.

## CleverTap<a class="h-anchor" href="#clevertap" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#clevertap}
1. In CleverTap, copy the **Account ID** and **Passcode** from the project's settings (and a second account's for sandbox events).
2. In FullRevenue, open **Integrations → CleverTap**, enter them, pick the **Region** and click **Connect CleverTap**.

Each event goes through CleverTap's [Upload API](https://developer.clevertap.com/docs/upload-events-api) with a profile update setting `rc_subscription_status`. The user is `$clevertapId` as `objectId` when set, else the app user id as `identity`. A replayed event is recorded again.

## Customer.io<a class="h-anchor" href="#customerio" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#customerio}
1. In Customer.io, open **Workspace Settings → API Credentials** and copy the Track API **Site ID** and **API key** (and a second workspace's for sandbox events).
2. In FullRevenue, open **Integrations → Customer.io**, enter the **Site ID** and **Track API key**, pick the **Region** (US or EU) and click **Connect Customer.io**.

Each event updates the person (`rc_subscription_status`, `app_user_id`, `$email` as `email`) and then records the event through the [Track API](https://docs.customer.io/integrations/api/track/). The person's id is `$customerioId` when set, else the app user id. The event id is derived from FullRevenue's, so a retry is not recorded twice.

## Discord<a class="h-anchor" href="#discord" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#discord}
1. In Discord, open the channel's settings, **Integrations → Webhooks → New Webhook**, and copy the webhook URL.
2. In FullRevenue, open **Integrations → Discord**, paste it as **Webhook URL** and click **Connect Discord**.

Purchases, trial starts, conversions and cancellations, renewals, cancellations, refunds, one-time purchases, billing issues, product changes and refund reversals post one message each, like [Slack](#slack). Sandbox events are labelled **Sandbox**; the default **Environment** is production. Mentions are turned off, so an app user id like `@everyone` never pings anyone.

## Intercom<a class="h-anchor" href="#intercom" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#intercom}
This sends subscription events to Intercom contacts. To show a customer's subscription next to each conversation in the Intercom inbox, see [Intercom inbox](#intercom-inbox).
1. In the Intercom Developer Hub, open your app's **Authentication** and copy the **Access token**.
2. In FullRevenue, open **Integrations → Intercom**, paste it, pick the **Data hosting region** (US, EU or Australia) and click **Connect Intercom**.

Each event is an Intercom [data event](https://developers.intercom.com/docs/references/rest-api/api.intercom.io/data-events/createdataevent) on the contact whose user id is your app user id (anonymous app user ids use `$email` instead, and are skipped without it), with `subscription_status` and up to 10 keys of metadata. Money events carry the revenue in cents; refunds carry none. Intercom answers 404 for a contact it does not have. Sandbox events go to the same workspace with `environment: SANDBOX` when the **Environment** includes sandbox.

## Iterable<a class="h-anchor" href="#iterable" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#iterable}
1. In Iterable, create a **server-side** API key (and one in a second project for sandbox events).
2. In FullRevenue, open **Integrations → Iterable**, enter the **Server-side API key** and **Sandbox server-side API key**, pick the **Data center** (US or EU), tick **Send paid events as Iterable purchases** if you want Iterable's revenue reports, and click **Connect Iterable**.

Each event goes to Iterable's `events/track` (or `commerce/trackPurchase` for paid events with the box ticked), then `users/update` sets `rc_subscription_status` ([Iterable API](https://api.iterable.com/api/docs)). The user is `$email`, else `$iterableUserId`, else the app user id. `$iterableCampaignId` and `$iterableTemplateId` attribute the event. The event id is Iterable's record id, so a retry updates the same record. Refunds go as events with negative revenue, never as purchases.

## OneSignal<a class="h-anchor" href="#onesignal" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#onesignal}
1. In OneSignal, open **Settings → Keys & IDs** and copy the **App ID** and an **App API key**.
2. In FullRevenue, open **Integrations → OneSignal**, enter them and click **Connect OneSignal**.

OneSignal gets no events: each event updates the user's [tags](https://documentation.onesignal.com/reference/update-user) with RevenueCat's tag names (`app_user_id`, `period_type`, `purchased_at`, `expiration_at`, `store`, `environment`, `last_event_type`, `product_id`, `entitlement_ids`, `active_subscription`, `subscription_status`, `grace_period_expiration_at`), for segments and messages. The user is `$onesignalUserId` (the OneSignal ID of the v5 SDKs) when set, else the app user id as `external_id` (set it with `OneSignal.login`). Anonymous app user ids are skipped.

## Google AdMob<a class="h-anchor" href="#google-admob" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-admob}
AdMob receives no events. Connecting it loads your ad unit names for the Ads Overview; rewarded ads and ad revenue work without it. See [Ads: AdMob](/docs/guides/ads#admob).

## Intercom inbox<a class="h-anchor" href="#intercom-inbox" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#intercom-inbox}
A Canvas Kit app that shows the customer's subscription status, plan, renewal date and total spent next to each conversation in Intercom. See [Support: Intercom](/docs/guides/support-integrations#intercom).

## Zendesk<a class="h-anchor" href="#zendesk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#zendesk}
A ticket sidebar app with the requester's entitlements, subscriptions, refunds and open tickets. See [Support: Zendesk](/docs/guides/support-integrations#zendesk).

## Scheduled data exports<a class="h-anchor" href="#scheduled-data-exports" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#scheduled-data-exports}
1. Create a bucket and credentials:
   - **Amazon S3:** an IAM user with `s3:PutObject` on `arn:aws:s3:::<bucket>/*` and `s3:ListBucket` on `arn:aws:s3:::<bucket>`, and its access key. Add `s3:AbortMultipartUpload` too, so a failed export can cancel its upload, and a [lifecycle rule that aborts incomplete multipart uploads](https://docs.aws.amazon.com/AmazonS3/latest/userguide/mpu-abort-incomplete-mpu-lifecycle-config.html) after a few days, so an upload cut off for good stops costing storage.
   - **Cloudflare R2:** an R2 API token with **Object Read & Write** on the bucket; use its access key ID and secret, and your account ID.
   - **Google Cloud Storage:** a service account with **Storage Object Creator** and **Storage Legacy Bucket Reader** on the bucket, and either its JSON key or an [HMAC key](https://cloud.google.com/storage/docs/authentication/hmackeys) for it (access ID and secret).
   - **Azure Blob Storage:** a container, and the storage account's connection string from **Security + networking → Access keys** in the Azure portal. A connection string with a shared access signature works too; it needs write and list on the container.
   - **Other S3-compatible storage** (MinIO and the like): choose Amazon S3 and fill in **Endpoint**.
   - **Email:** no bucket. Add up to 25 recipients; each must be a member of the project.
2. In FullRevenue, open **Integrations → Scheduled Data Exports → New export**, fill in the destination and credentials, pick the tables and their columns, the format and the schedule, and click **Create export**.
3. Click **Check bucket**, then **Run now** for the first export. Later runs follow the schedule.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/integrations/exports</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Warehouse","destination":"r2","config":{"bucket":"revenue-exports","prefix":"fullrevenue","account_id":"</span><span style="color:var(--code-punct)">'"$</span><span style="color:var(--code-string)">CF_ACCOUNT_ID</span><span style="color:var(--code-punct)">"'</span><span style="color:var(--code-string)">","access_key_id":"</span><span style="color:var(--code-punct)">'"$</span><span style="color:var(--code-string)">R2_KEY_ID</span><span style="color:var(--code-punct)">"'</span><span style="color:var(--code-string)">"},"credentials":{"secret_access_key":"</span><span style="color:var(--code-punct)">'"$</span><span style="color:var(--code-string)">R2_SECRET</span><span style="color:var(--code-punct)">"'</span><span style="color:var(--code-string)">"},"format":"parquet","schedule":"daily","hour_utc":3,"tables":["transactions","events"]}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

- **Files:** `<prefix>/<YYYY-MM-DD>/<table>_<YYYYMMDDTHHMMSSZ>.csv.gz` (or `.csv`, `.parquet`). The date is the end of the window the file covers. CSV is one file per table however big, as at RevenueCat; tick **Split into files of 10,000 rows** (`split_files`) to get `_part2`, `_part3` ... instead. Exports created before October 4, 2026 keep their split files, so pipelines that read `_partN` files keep working; untick the box to switch one to a single file. Parquet is always split every 10,000 rows.
- **Big CSV files** go up in pieces while the export runs: a multipart upload to S3, R2 and Google Cloud Storage, blocks to Azure. A gzip file is made of several gzip members one after another, which `gzip -d`, Python's `gzip` module and pandas read as one file. A run that fails for good cancels its multipart upload (Azure drops blocks never committed after 7 days), so no half-written file is left.
- **Formats:** CSV (comma-separated, header row, gzip by default, times in UTC as `YYYY-MM-DD HH:MM:SS`) or Parquet (Snappy, typed columns: timestamps, integers, decimals, booleans and JSON).
- **Schedule:** every 4, 6, 8 or 12 hours counted from an hour you pick (from 03:00 UTC every 6 hours runs at 03:00, 09:00, 15:00 and 21:00), every day at an hour you pick (UTC), or every week on a day you pick. **Run now** queues one at once.
- **Columns:** each table has a column picker. Leave every box ticked to get every column, including columns added later. A change applies from the next run. `GET /v2/projects/{project_id}/integrations/exports/columns` lists the columns and their types.
- **Email:** after each run, every recipient gets one email with a download link per file. The links need no sign-in and work for 7 days; then FullRevenue deletes the files. A recipient who leaves the project stops getting the emails. Add an optional subject prefix (up to 200 characters) to filter the emails.
- **New and changed only** (default): each run exports what changed since the previous successful run of that table. The first run of a table is always complete. A refunded transaction is exported again with `price_in_usd` 0 and `refunded_at` set, so keep the latest row per `store_transaction_id` by `updated_at`. **Everything, every time** writes full tables.
- **Failures:** a run that hits a temporary error retries after 10 and 30 minutes; files are overwritten, so a retry never duplicates. The run history shows each file, its rows and size, and any error.

### Tables<a class="h-anchor" href="#tables" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#tables}
- **transactions:** one row per purchase, trial and renewal, with the column names of RevenueCat's transactions export: `rc_original_app_user_id`, `rc_last_seen_app_user_id_alias`, `country`, `country_source`, `product_identifier`, `product_display_name`, `product_duration`, `start_time`, `end_time`, `grace_period_end_time`, `effective_end_time`, `store`, `is_auto_renewable`, `is_trial_period`, `is_in_intro_offer_period`, `is_sandbox`, `price_in_usd`, `purchase_price_in_usd`, `takehome_percentage`, `tax_percentage`, `commission_percentage`, `store_transaction_id`, `original_store_transaction_id`, `refunded_at`, `unsubscribe_detected_at`, `billing_issues_detected_at`, `purchased_currency`, `price_in_purchased_currency`, `purchase_price_in_purchased_currency`, `entitlement_identifiers`, `renewal_number`, `is_trial_conversion`, `presented_offering`, `ownership_type`, `reserved_subscriber_attributes`, `custom_subscriber_attributes`, `platform`, `updated_at`, `offer`, `offer_type`, `first_seen_time`, `auto_resume_time`, `app_id`.
- **customers:** `rc_original_app_user_id`, `rc_last_seen_app_user_id_alias`, `aliases`, `first_seen_time`, `last_seen_time`, `platform`, `app_version`, `country`, `sdk_version`, `original_purchase_time`, the two attribute columns, `updated_at`.
- **subscriptions:** the current state of each subscription: store, product, dates, period type, cancellation, billing issue, refund, price, country, presented offering, `updated_at`.
- **events:** every event webhooks receive: `event_id`, `type`, `event_time`, `recorded_at`, `environment`, `app_id`, the customer's ids, product, store, price, and `payload` (the webhook body as JSON).
- **paywall_events:** the paywall events the SDKs send (impressions, closes, cancels, purchases started and failed): `id`, `occurred_at`, `received_at`, `app_id`, `app_user_id`, `customer_id`, `type`, `is_sandbox`, `paywall_id`, `offering_id`, `session_id`, `paywall_revision`, `locale`, `display_mode`, `package_id`, `product_id` and `payload` (the event as JSON). Incremental runs take the events received since the last run, so a late event is still exported once.
- **virtual_currency:** the in-app currency ledger, with the columns of [RevenueCat's In-App Currency export](https://www.revenuecat.com/docs/integrations/scheduled-data-exports): `rc_original_app_user_id`, `rc_last_seen_app_user_id_alias`, `transaction_type` (`PURCHASE`, `GRANT` or `DEDUCTION`), `currency_code`, `adjustment_amount`, `updated_balance` (the balance after the change, never below zero), `event_timestamp`, `updated_at`, `idempotency_key`, and for purchases `store`, `is_sandbox`, `store_transaction_id`, `product_identifier`, `price_in_usd` (0 once refunded), `purchase_price_in_usd`, `purchased_currency`, `price_in_purchased_currency`, `purchase_price_in_purchased_currency`. Once the purchase is refunded, its row also has `refund_amount_usd`, `refund_amount_in_purchased_currency` and `refund_type` (`FULL`, or `PARTIAL` when the refund is below the price). A refund does not take currency back in FullRevenue, so there are no `REFUND_REMOVAL` rows. Incremental runs take new changes and purchases refunded since the last run; key rows on `idempotency_key` and `currency_code`. Only purchase rows know their environment, so grants and spends appear in production and sandbox exports alike.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">SQL</span><button type="button" class="copy" aria-label="Copy SQL code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="sql"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">-- Monthly revenue from the transactions files, net of refunds.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">SELECT</span><span style="color:var(--code-fg)"> DATE_TRUNC(</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">month</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-fg)">, start_time) </span><span style="color:var(--code-keyword)">AS</span><span style="color:var(--code-keyword)"> month</span><span style="color:var(--code-fg)">, </span><span style="color:var(--code-function)">SUM</span><span style="color:var(--code-fg)">(price_in_usd) </span><span style="color:var(--code-keyword)">AS</span><span style="color:var(--code-fg)"> revenue</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">FROM</span><span style="color:var(--code-fg)"> transactions </span><span style="color:var(--code-keyword)">WHERE</span><span style="color:var(--code-keyword)"> NOT</span><span style="color:var(--code-fg)"> is_sandbox </span><span style="color:var(--code-keyword)">GROUP BY</span><span style="color:var(--code-constant)"> 1</span><span style="color:var(--code-keyword)"> ORDER BY</span><span style="color:var(--code-constant)"> 1</span><span style="color:var(--code-fg)">;</span></span></code></pre></div>

## Self-hosting notes<a class="h-anchor" href="#self-hosting-notes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#self-hosting-notes}
- Set `FULLREVENUE_ENCRYPTION_KEY` (`openssl rand -base64 32`) in `.env` so integration keys are encrypted at rest. Without it the key is derived from `FULLREVENUE_SIGNING_KEY`; with neither, they are stored unencrypted (never shown by the API). To change the key without entering the keys again, follow [Encryption key](/docs/guides/self-hosting#encryption-key).
- Deliveries and exports run in the server's background job, every 30 seconds on Node and every minute on FullRevenue Cloud.
- Parquet works on both, since the writer is plain JavaScript.
