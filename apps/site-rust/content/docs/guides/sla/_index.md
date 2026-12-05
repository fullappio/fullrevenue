+++
title = "What does the FullRevenue SLA promise? | FullRevenue Docs"
description = "9% monthly uptime for the purchase path on FullRevenue Cloud, with service credits, and support response times from 1 hour for failing purchases, on Cloud and self-hosted."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "sla"
path = "/docs/guides/sla"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What does the FullRevenue SLA promise? {#what-does-the-fullrevenue-sla-promise}

FullRevenue Enterprise customers get two promises. On **FullRevenue Cloud**, the purchase path is up **99.9% of each calendar month**, or the month earns a service credit. On **Cloud and self-hosted**, we **answer within 1 hour, at any hour, when purchases are failing in production**, and faster than our standard support for everything else. Pro and the open-source server have no SLA. Pro includes email support with a first reply within 2 business days, which is a support target, not an SLA.

Your order form is the contract. If it says something different from this page, the order form wins.

## Uptime on FullRevenue Cloud<a class="h-anchor" href="#uptime-on-fullrevenue-cloud" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#uptime-on-fullrevenue-cloud}
**The purchase path** is what your apps need to sell and unlock access: the SDK endpoints (`/v1/receipts`, `/v1/subscribers/…`, offerings, product entitlement mapping, identify and alias) and the App Store and Google Play notification endpoints. The dashboard, the REST API, charts, exports and integrations are covered by support response times, not by the uptime number.

**How it is measured.** External checks call the purchase path every minute from at least three regions. A minute counts as down when the checks fail from two or more regions, or when more than 5% of real purchase-path requests in that minute get a 5xx answer or no answer within 30 seconds. Monthly uptime is the share of the month's minutes that were not down.

**Service credits**, as a share of that month's Enterprise fee:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Monthly uptime</th>
<th>Credit</th>
</tr>
</thead>
<tbody>
<tr>
<td>99.9% or more</td>
<td>none</td>
</tr>
<tr>
<td>below 99.9%</td>
<td>10%</td>
</tr>
<tr>
<td>below 99.5%</td>
<td>25%</td>
</tr>
<tr>
<td>below 99.0%</td>
<td>50%</td>
</tr>
</tbody>
</table></div>

Ask for a credit within 30 days of the month's end by email or in your Slack channel. Credits come off the next invoice and are the only remedy for missed uptime.

**Not counted as down:**
- Problems at Apple, Google, Amazon or Stripe. FullRevenue keeps answering from its own records while a store is down, and catches up when the store is back.
- Requests your account sends above its rate limits, or that our terms do not allow.
- Features marked beta, and anything you changed (a wrong key, a deleted app, a paused webhook).
- Events outside reasonable control, such as a regional outage of our cloud provider declared by that provider.

The SDKs soften short outages on their own: they keep a cached customer info, and they keep and retry any receipt post that gets a 5xx answer ([offline entitlements](/docs/guides/offline-entitlements)).

## Support response times (Cloud and self-hosted)<a class="h-anchor" href="#support-response-times-cloud-and-self-hosted" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#support-response-times-cloud-and-self-hosted}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Severity</th>
<th>Example</th>
<th>First response</th>
</tr>
</thead>
<tbody>
<tr>
<td>1. Purchases failing</td>
<td>Production apps cannot buy or unlock, or customers lose access</td>
<td><strong>1 hour, 24 hours a day, every day</strong></td>
</tr>
<tr>
<td>2. A feature is broken</td>
<td>Webhooks stopped, a chart is wrong, the dashboard will not load</td>
<td>4 business hours</td>
</tr>
<tr>
<td>3. A question</td>
<td>How to set something up, a feature request</td>
<td>1 business day</td>
</tr>
</tbody>
</table></div>

Business hours are 9:00 to 18:00 US Pacific time, Monday to Friday. Enterprise support comes through a private Slack channel with a named engineer; email works too. For severity 1, we keep you updated at least every hour until it is fixed, and send a written report of what happened and what changes within 5 business days.

## Self-hosted servers<a class="h-anchor" href="#self-hosted-servers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#self-hosted-servers}
You run the servers, so **uptime is yours**, and we promise the support response times above, including for your infrastructure when FullRevenue is involved. The [high-availability setups](/docs/guides/high-availability) are designed so that no single server, zone or database instance stops purchases: two or more replicas in different zones, a Postgres standby with automatic failover, health checks that take a replica out before it stops, and upgrades one replica at a time.

We also:
- fix a security problem rated critical in the server within 7 days of confirming it, and tell Enterprise customers before the fix is public;
- keep each release able to run next to the one before it during an upgrade, or say in the release notes when it cannot.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Enterprise](/docs/guides/enterprise)
- [High availability](/docs/guides/high-availability)
- [Offline entitlements](/docs/guides/offline-entitlements)
- [Pricing](https://up.vocostar.com/pricing)
