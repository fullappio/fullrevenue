+++
title = "Benchmarks | FullRevenue Docs"
description = "Compare your trial conversion, churn, refund rate, LTV, ARPU and prices with similar apps on FullRevenue Cloud."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "benchmarks"
path = "/docs/guides/benchmarks"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Benchmarks {#benchmarks}

**Benchmarks show where your app stands against similar apps, on FullRevenue Cloud.** Open **Analytics > Benchmarks** to see your last 12 months next to the 25th, 50th and 75th percentile of apps in the same category, and your biggest opportunity.

Benchmarks exist only on FullRevenue Cloud. A self-hosted server computes nothing and shares nothing; its sidebar has no Benchmarks page.

## Turn on sharing<a class="h-anchor" href="#turn-on-sharing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#turn-on-sharing}
Sharing is off for every project until an admin turns it on. Only projects that share see peer numbers.

1. Open **Analytics > Benchmarks** (or **Project settings > Benchmarks**).
2. Pick your app's **category**: Business, Education, Gaming, Health & Fitness, Media & Entertainment, Photo & Video, Productivity, Shopping, Social & Lifestyle, Travel, Utilities or Other.
3. Select **Share and compare**.

Your own numbers appear within a minute. Your project joins the peer groups at the next nightly run, at 02:00 UTC. The change is in the project's audit log as `benchmarks_settings_updated`.

## What is shared, and what is never shown<a class="h-anchor" href="#what-is-shared-and-what-is-never-shown" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-shared-and-what-is-never-shown}
- **Only percentiles of groups of 10 or more apps from 10 or more different accounts.** A group is one category, platform and country. If fewer than 10 sharing apps of 10 different accounts have enough data for a metric in a group, that group shows nothing, so one account cannot fill a group with apps of its own around someone else's. The 10th and 90th percentiles appear only from 20 apps and 20 accounts.
- **No app, customer or exact count.** FullRevenue never shows which apps are in a group, any app's value, a mean, a minimum or a maximum. The number of apps is rounded down to a multiple of 5 ("25+ apps").
- **Your values stay yours.** Your own values are shown only to your project. Turning sharing off removes them from every group at once.
- **Small apps do not count.** An app contributes to a metric only with enough data of its own (100 new customers for initial conversion, conversion to paying and LTV per customer; 20 finished trials for trial conversion; 20 paying customers for LTV per paying customer; 50 subscription-months for churn; 50 transactions for refund rate; 20 purchases for each price), so one tiny app cannot move a percentile.
- **Production only.** Sandbox and Test Store purchases are never included. The nightly job runs inside FullRevenue Cloud; nobody reads production data from a laptop to build it.

## The metrics<a class="h-anchor" href="#the-metrics" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-metrics}
Each metric uses the same definition as its chart, over the last 12 complete months in US dollars, so your value matches the chart it links to.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Metric</th>
<th>Definition</th>
<th>Better</th>
</tr>
</thead>
<tbody>
<tr>
<td>Initial conversion (7 days)</td>
<td>New customers who started a trial or bought anything within 7 days of first being seen</td>
<td>Higher</td>
</tr>
<tr>
<td>Trial conversion</td>
<td>Finished free trials that converted to paid</td>
<td>Higher</td>
</tr>
<tr>
<td>Conversion to paying (7 days)</td>
<td>New customers who paid within 7 days and were not refunded in that time</td>
<td>Higher</td>
</tr>
<tr>
<td>Monthly churn</td>
<td>Paid subscriptions that ended in a month ÷ those active when it started</td>
<td>Lower</td>
</tr>
<tr>
<td>Refund rate</td>
<td>Paid transactions refunded</td>
<td>Lower</td>
</tr>
<tr>
<td>Realized LTV per customer (30 days)</td>
<td>Revenue of new customers in their first 30 days ÷ new customers</td>
<td>Higher</td>
</tr>
<tr>
<td>Realized LTV per paying customer (30 days)</td>
<td>The same revenue ÷ customers who paid in those 30 days</td>
<td>Higher</td>
</tr>
<tr>
<td>ARPU (monthly)</td>
<td>Revenue ÷ active customers, per month</td>
<td>Higher</td>
</tr>
<tr>
<td>Monthly price, Annual price</td>
<td>Median price paid for 1-month and 1-year subscriptions</td>
<td>Neither</td>
</tr>
</tbody>
</table></div>

## Read the page<a class="h-anchor" href="#read-the-page" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#read-the-page}
- **Category, platform, country:** compare with your category or all categories, all platforms, iOS or Android, and all countries or one country where enough apps share.
- **Each row:** your value with how much data it rests on, a bar with the middle half of apps (25th to 75th percentile), the median line and your value as the gold square, the percentiles, and where you stand (top quarter, above median, below median, bottom quarter).
- **Your biggest opportunity:** the metric where you are furthest below the median. **Open the chart** to see it over time, or **Ask FullRevenue AI** how to improve it.

If a group shows "Fewer than 10 apps share data", choose **Compare with all apps**.

## Use the API<a class="h-anchor" href="#use-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-the-api}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># Your values against Health &#x26; Fitness apps on iOS</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT/benchmarks?category=health_fitness&#x26;platform=ios</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic"># Share (admins, or a key with project_configuration:projects:read_write)</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT/benchmarks/settings</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">content-type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"share": true, "category": "health_fitness"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><p>See the <a href="/docs/api/extensions#benchmarks">API reference</a>. FullRevenue AI's <code>get-benchmarks</code> tool reads the same numbers.</p>

## Differences from RevenueCat<a class="h-anchor" href="#differences-from-revenuecat" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#differences-from-revenuecat}
RevenueCat's Benchmarks compare 7 metrics with apps in the same store and primary category over 12 months, and show a group when it has enough apps to stay anonymous, without publishing the minimum ([Benchmarks](https://www.revenuecat.com/docs/dashboard-and-metrics/benchmarks)). FullRevenue adds ARPU and prices, splits by platform and country, publishes the 10-app threshold, and counts only projects that opt in.
