+++
title = "How do I filter, save and export customer lists? | FullRevenue Docs"
description = "The Customers page has built-in lists (all, active subscribers, sandbox, non-subscription, expired), saved audiences, filters from the audience condition builder,\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "customer-lists"
path = "/docs/guides/customer-lists"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I filter, save and export customer lists? {#how-do-i-filter-save-and-export-customer-lists}

Open **Customers**. The rail on the left holds the lists:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>List</th>
<th>Who is in it</th>
</tr>
</thead>
<tbody>
<tr>
<td>All customers</td>
<td>Everyone the SDK or a store notification has told FullRevenue about</td>
</tr>
<tr>
<td>Active subscribers</td>
<td>Customers with an active production subscription, trials included</td>
</tr>
<tr>
<td>Sandbox</td>
<td>Customers with a sandbox purchase</td>
</tr>
<tr>
<td>Non-subscription</td>
<td>Customers with a production one-time purchase</td>
</tr>
<tr>
<td>Expired</td>
<td>Subscribers whose production subscriptions have all ended</td>
</tr>
<tr>
<td>Your audiences</td>
<td>Audiences you saved here or under Targeting</td>
</tr>
</tbody>
</table></div>

Four cards sum up the list: customers, trialing subscribers, paid subscribers and total revenue (production, in USD).

## Sort and hide IDs<a class="h-anchor" href="#sort-and-hide-ids" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sort-and-hide-ids}
The list starts with the most recently seen customers, and the **Last seen** header shows that order. Select another column header to sort by it: customer (app user ID), subscription status, auto-renewal, first seen or spent. The first click puts the newest dates, the biggest spend, app user IDs from A to Z, active subscriptions and auto-renewal on first; the next click flips it. Customers with the same value keep the last-seen order. In both directions, anonymous IDs (`$RCAnonymousID:…`) come after named app user IDs, and customers without an auto-renewal value come last. The sort stays in the page address, so a shared link opens in the same order, and **Export all** uses it too. Through the API: `?sort=spent_in_usd&direction=desc`.

The eye button in the Customer header hides app user IDs and emails on screen, for screen sharing and demos. Rows still open the customer. The setting is remembered in this browser.

## Filter and save<a class="h-anchor" href="#filter-and-save" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#filter-and-save}
Select **Filter** and add conditions: country, platform, app version, subscription status, entitlements, total spent, first or last seen, first purchase, last renewal, email, attribution (media source, campaign, ad group, keyword, ad, creative; the value box suggests your project's values, and Apple Search Ads campaigns match by name once [names are loaded](/docs/guides/attribution#name-your-apple-search-ads-campaigns)) or any custom attribute. Conditions in a group must all match; groups are alternatives. **Search** matches part of an app user ID or email.

**Save audience** keeps the filter as an audience. It appears in the rail, and you can use it in targeting rules, experiments, refund policies and win-back campaigns.

## Export<a class="h-anchor" href="#export" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#export}
**Export all** downloads the list as CSV: app user ID, email, subscription status, auto-renewal status, first and last seen, spent, latest product, store and purchase date, country and platform. Through the API: `GET /v2/projects/{project_id}/customer_lists/export?list=active` ([API reference](/docs/api/extensions#customer-lists)).

## Large projects<a class="h-anchor" href="#large-projects" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#large-projects}
Lists, cards and exports cover every customer of the project, and the counts are exact. Built-in lists, search and sorting run in the database, so they answer straight away at any size. Filters and saved audiences check each customer's full profile; on a project with more than 5,000 customers their cards are counted in the background. The cards show **Counting…** for a minute or two the first time, then the exact numbers, and say when they were counted if that was more than two minutes ago. A count is refreshed after ten minutes. The rows themselves never wait for a count. On a very large project a filtered page can show fewer rows than usual with a next page: FullRevenue checks up to 20,000 customers per page so the page always answers. **Export all** writes up to 100,000 rows per file; for more, use [data exports](/docs/guides/integrations). Through the API the summary has `is_counting` and `counted_at`. Refund Control policy counts, audience previews and win-back previews are counted the same way.
