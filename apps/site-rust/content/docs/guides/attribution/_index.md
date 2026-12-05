+++
title = "Attribution | FullRevenue Docs"
description = "See which ad networks, campaigns, ad groups and keywords bring paying customers."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "attribution"
path = "/docs/guides/attribution"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Attribution {#attribution}

**FullRevenue keeps where each customer came from and shows how much each campaign earns.** The attribution your app already sends through the RevenueCat SDK (media source, campaign, ad group, keyword, ad, creative, Apple Search Ads and partner ids) becomes one attribution record per customer. Every chart can filter and segment by it, and **Analytics > Attribution** shows revenue by campaign.

## Where attribution comes from<a class="h-anchor" href="#where-attribution-comes-from" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-attribution-comes-from}
You do not need anything on the server. FullRevenue reads the reserved attributes the SDK and your attribution partner already set:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Source</th>
<th>What arrives</th>
</tr>
</thead>
<tbody>
<tr>
<td>Your app or your attribution partner's callback</td>
<td><code>setMediaSource</code>, <code>setCampaign</code>, <code>setAdGroup</code>, <code>setAd</code>, <code>setKeyword</code>, <code>setCreative</code> in the SDK (or the same <code>$mediaSource</code> … attributes through <code>POST /v1/subscribers/{app_user_id}/attributes</code>)</td>
</tr>
<tr>
<td>Apple Search Ads</td>
<td>With <code>Purchases.shared.attribution.enableAdServicesAttributionTokenCollection()</code>, the iOS SDK posts an AdServices token. FullRevenue asks Apple's attribution API for the campaign, ad group, keyword and ad ids, the claim type and the country</td>
</tr>
<tr>
<td>AppsFlyer, Adjust, Branch, Kochava, Singular, Tenjin, Airbridge</td>
<td>The partner's device id (<code>$appsflyerId</code>, <code>$adjustId</code> …) the SDK helpers set, kept with the record so you can match it in the partner's dashboard</td>
</tr>
<tr>
<td>Your backend</td>
<td><code>POST /v2/projects/{project_id}/customers/{customer_id}/attributes</code> with a secret key</td>
</tr>
<tr>
<td>Import from RevenueCat</td>
<td>Attribution attributes imported with <code>fullrevenue-cli import</code> (<code>POST /v2/projects/{project_id}/import/customers</code>) fill the record</td>
</tr>
</tbody>
</table></div>

Attribution attributes (`$mediaSource`, `$campaign`, `$adGroup`, `$ad`, `$keyword`, `$creative`, `$appleAds*`, `$claimType`, `$conversionType`) are write-once from the SDK, as in RevenueCat. Once a value is stored, a different value or a clear sent through `POST /v1/subscribers/{app_user_id}/attributes` or a receipt's `attributes` is ignored, so a reinstall or a partner resending its conversion data never replaces the original install's attribution. Apple's AdServices attribution is written once too. Partner device ids follow the newest value. To correct or clear attribution, use `POST /v2/projects/{project_id}/customers/{customer_id}/attributes` with a secret key; the record follows.

### Name your Apple Search Ads campaigns<a class="h-anchor" href="#name-your-apple-search-ads-campaigns" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#name-your-apple-search-ads-campaigns}
Apple's attribution API returns ids, not names. To see campaign and ad group names, connect an Apple Search Ads API user under **Integrations > Apple Search Ads** and load the names (see [Apple Search Ads](/docs/guides/integrations#apple-search-ads)). Every customer attributed to those campaigns then shows the name, in charts, the report and filters, and keeps the id next to it. Keywords show Apple's keyword id unless `$keyword` was set before the AdServices lookup stored the id, or your backend sets it through the REST API v2.

## Segment any chart by campaign<a class="h-anchor" href="#segment-any-chart-by-campaign" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#segment-any-chart-by-campaign}
On **Analytics > Charts**, open **Segment** and pick one of the **Attribution** options: media source, campaign, ad group, keyword, ad or creative. **Filter** has the same six. They are customer dimensions, like country: a filter keeps the matching customers and everything they bought. Customers without attribution appear as **No attribution**. The API takes the same names, for example:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT/charts/revenue?resolution=month&#x26;segment=campaign</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

## Revenue by campaign<a class="h-anchor" href="#revenue-by-campaign" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#revenue-by-campaign}
**Analytics > Attribution** groups the new customers of a date range by media source, campaign, ad group or keyword. Pick a media source first to see only its campaigns.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Column</th>
<th>What it counts</th>
</tr>
</thead>
<tbody>
<tr>
<td>New customers</td>
<td>Customers whose cohort date (the earlier of first seen and first purchase) is in the range</td>
</tr>
<tr>
<td>Trials, Paying, Conv.</td>
<td>Customers who started a trial; customers whose first payment was not refunded; paying ÷ new customers</td>
</tr>
<tr>
<td>Day 0, Day 7, Day 30, To date</td>
<td>Revenue of those customers on their first day, through day 7, through day 30, and so far: purchases and renewals minus refunds, in US dollars at the purchase date, production only, ads excluded</td>
</tr>
<tr>
<td>Per customer</td>
<td>Revenue to date ÷ new customers</td>
</tr>
<tr>
<td>Spend, ROAS</td>
<td>Type what you spent on a row; ROAS is revenue ÷ spend, to date and at day 7 and day 30</td>
</tr>
</tbody>
</table></div>

A value marked `*` can still grow: some customers in the row have not reached day 7 or day 30 yet. Spend stays in your browser; **CSV** downloads the table with spend and ROAS. The icons on each row open the Revenue chart and the Customers list filtered to that row.

The API returns the same table:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT/attribution/report?group_by=campaign&#x26;media_source=Apple%20Search%20Ads&#x26;start_date=2026-09-01&#x26;end_date=2026-09-30</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

## Filter customers and build audiences<a class="h-anchor" href="#filter-customers-and-build-audiences" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#filter-customers-and-build-audiences}
In **Customers > Filter** and in Targeting audiences, the conditions **Media source**, **Campaign**, **Ad group**, **Keyword**, **Ad** and **Creative** read the same record, and the value box suggests the values your project has. Save the filter as an audience to target an offering or an experiment at customers from one campaign. A customer's page shows their attribution, and `GET /v2/projects/{project_id}/customers/{customer_id}/attribution` returns it.

## Differences from RevenueCat<a class="h-anchor" href="#differences-from-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#differences-from-revenuecat}
- RevenueCat's charts segment by Apple Search Ads attribution source, campaign, ad group, keyword and claim type ([Charts](https://www.revenuecat.com/docs/dashboard-and-metrics/charts)). FullRevenue offers media source, campaign, ad group, keyword, ad and creative for every source, not only Apple Search Ads.
- Attribution attributes are write-once from the SDK, as RevenueCat documents ([Customer attributes](https://www.revenuecat.com/docs/customers/customer-attributes)). In FullRevenue your backend can still correct or clear them with the REST API v2.
- Ad spend is typed in on the page; FullRevenue does not import spend from ad networks yet.
