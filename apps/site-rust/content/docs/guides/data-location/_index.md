+++
title = "Where is my FullRevenue data stored, and can I keep it in the EU?"
description = "FullRevenue Cloud runs in the US today and has no EU region yet. Enterprise records a US or EU region on each organization and project; on Cloud each region is its own\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "data-location"
path = "/docs/guides/data-location"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Where is my FullRevenue data stored, and can I keep it in the EU? {#where-is-my-fullrevenue-data-stored-and-can-i-keep-it-in-the-eu}

**FullRevenue Cloud runs in the US today.** It has no EU region yet. A server you run yourself keeps its data wherever you run FullRevenue and its Postgres, so you choose the country.

Data location is part of [FullRevenue Enterprise](/docs/guides/enterprise) (the `data_location` feature). It records a region, **United States** (`us`) or **European Union** (`eu`), on each organization and each of its projects. RevenueCat stores data in the US ([DPA](https://www.revenuecat.com/dpa)).

## Set a region<a class="h-anchor" href="#set-a-region" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#set-a-region}
- **Organization default:** **Organization settings → Data location → Default for new projects**. Organization admins change it.
- **A project:** pick its region in the **Projects** list on the same tab.
- **A project you move into an organization** is recorded in the region of the server it lives on. Moving it in moves no data.

## Self-hosted servers<a class="h-anchor" href="#self-hosted-servers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#self-hosted-servers}
The region is a record for you and for a later move to FullRevenue Cloud. FullRevenue moves nothing and refuses nothing because of it. Both regions can be picked.

## FullRevenue Cloud<a class="h-anchor" href="#fullrevenue-cloud" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#fullrevenue-cloud}
Each region is meant to be a separate deployment, with its own server, database and addresses, and nothing shared between them. A project's customers, purchases, events and audit logs live only in its region's database.

When more than one region is set up, each deployment refuses requests for projects stored in another region before any route runs:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Request</th>
<th>Answer</th>
</tr>
</thead>
<tbody>
<tr>
<td>REST API v2 and the dashboard (<code>/v2/projects/{project_id}/...</code>)</td>
<td><strong>421</strong> with the right region's addresses</td>
</tr>
<tr>
<td>SDK calls (<code>/v1/...</code>, <code>/rcbilling/...</code>) and store notifications</td>
<td><strong>503</strong> with <code>Retry-After: 60</code></td>
</tr>
</tbody>
</table></div>

The 421 body names the region and where to go:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">error</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">invalid_request</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">message</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">This project's data is stored in the European Union region; use https://eu.example.com. This server does not process it.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">region</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">eu</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">api_url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://eu.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">app_url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://eu.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">doc_url</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/docs/guides/data-location</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">retryable</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> false</span><span style="color:var(--code-punct)"> }</span></span></code></pre></div>

SDK calls get a 503, not a 4xx, on purpose. A 4xx would make the RevenueCat SDK finish a purchase this deployment never recorded. A 503 makes the app retry and the stores redeliver their notifications.

**A project stays in the region where its data is.** With several regions, the dashboard only offers the deployment's own region. Asking for the other one answers 422 with that region's dashboard address. Moving a project's existing data between regions is a support job: open [a GitHub issue](https://github.com/fullappio/fullrevenue/issues).

**Today Cloud has one region, the US.** No EU deployment exists yet, so the Cloud dashboard offers only the US region and the Data location tab says so.

## Do it with the API<a class="h-anchor" href="#do-it-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-the-api}
Organization admins, with a dashboard session. Details: [Enterprise API](/docs/api/enterprise#organizations).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Task</th>
<th>Request</th>
</tr>
</thead>
<tbody>
<tr>
<td>Set the organization's default region</td>
<td><code>POST /v2/organizations/{org_id}</code> with <code>{"region": "eu"}</code></td>
</tr>
<tr>
<td>Set a project's region</td>
<td><code>POST /v2/organizations/{org_id}/projects/{project_id}/region</code> with <code>{"region": "eu"}</code></td>
</tr>
<tr>
<td>See every project's region</td>
<td><code>GET /v2/organizations/{org_id}/projects</code></td>
</tr>
</tbody>
</table></div>

`GET /v2/organizations/{org_id}` returns `selectable_regions` (the regions this server accepts) and `region_enforced` (whether it refuses other regions' projects).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Self-hosting](/docs/guides/self-hosting)
- [Enterprise](/docs/guides/enterprise)
- [Audit retention and exports](/docs/guides/audit-retention-and-exports)
