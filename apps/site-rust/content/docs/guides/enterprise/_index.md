+++
title = "Enterprise | FullRevenue Docs"
description = "Organizations, custom roles and single sign-on are included with Pro on Cloud, or with an Enterprise licence when self-hosting."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "enterprise"
path = "/docs/guides/enterprise"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Which FullRevenue plan has organizations, SSO and the other team features, and how do I turn them on? {#which-fullrevenue-plan-has-organizations-sso-and-the-other-team-features-and-how-do-i-turn-them-on}

**Organizations, custom roles and single sign-on are included with Pro on Cloud, or with an Enterprise licence when self-hosting. Enterprise adds SCIM, long audit retention, signed compliance exports, data location, the SLA and a commercial licence to self-host.** [Start for free on Cloud](https://up.vocostar.com/signup).

The team features are the code in the `ee/` folder of the server. It is under the FullRevenue Enterprise License, not AGPL-3.0. **On a self-hosted server, every `ee/` feature needs an Enterprise licence key** in `FULLREVENUE_LICENSE_KEY`, exactly as before. Without the key, the server never loads `ee/`: no route, page or response changes. `FULLREVENUE_EE_DEV=true` turns them on for development and testing only. On FullRevenue Cloud you set no key: your plan decides.

## What each plan includes<a class="h-anchor" href="#what-each-plan-includes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-each-plan-includes}

FullRevenue Cloud has two plans. Building and testing are free, no card needed. Add a card when you go live; Pro costs $0 until your apps make $10,000 a month.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Feature</th>
<th>Pro</th>
<th>Enterprise</th>
</tr>
</thead>
<tbody>
<tr>
<td>Price</td>
<td>$0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month</td>
<td>Custom pricing from $50,000 a year</td>
</tr>
<tr>
<td>Tracked revenue</td>
<td>Up to $1,000,000 a month</td>
<td>No limit</td>
</tr>
<tr>
<td>Every product feature: paywalls, experiments, charts, integrations and webhooks</td>
<td>Yes</td>
<td>Yes</td>
</tr>
<tr>
<td>Unlimited apps, projects and teammates</td>
<td>Yes</td>
<td>Yes</td>
</tr>
<tr>
<td>Admin, Developer and Viewer roles</td>
<td>Yes</td>
<td>Yes</td>
</tr>
<tr>
<td>Organizations</td>
<td>Yes</td>
<td>Yes</td>
</tr>
<tr>
<td>Custom roles</td>
<td>Yes</td>
<td>Yes</td>
</tr>
<tr>
<td>Single sign-on (SAML 2.0, OpenID Connect, verified domains, required SSO)</td>
<td>Yes</td>
<td>Yes</td>
</tr>
<tr>
<td>SCIM provisioning</td>
<td>No</td>
<td>Yes</td>
</tr>
<tr>
<td>Project audit log</td>
<td>Kept 90 days</td>
<td>Kept 30 days to 10 years, or forever</td>
</tr>
<tr>
<td>Signed compliance exports</td>
<td>No</td>
<td>Yes</td>
</tr>
<tr>
<td>Data location settings (US or EU)</td>
<td>No</td>
<td>Yes; Cloud runs in the US only today</td>
</tr>
<tr>
<td>Support</td>
<td>Email, first reply within 2 business days</td>
<td>1-hour support when purchases fail, and the <a href="/docs/guides/sla">SLA</a> response times</td>
</tr>
<tr>
<td>99.9% uptime SLA</td>
<td>No</td>
<td>Yes (<a href="/docs/guides/sla">SLA</a>)</td>
</tr>
<tr>
<td>Commercial licence to self-host with every <code>ee/</code> feature</td>
<td>No</td>
<td>Yes</td>
</tr>
</tbody>
</table></div>

An account with no plan is still building: everything works until its first live sale, and it then has 14 days to start Pro. It has no `ee/` features. See [Cloud billing](/docs/guides/cloud-billing#the-go-live-gate).

Cloud prices and the billing rules are on [Cloud billing](/docs/guides/cloud-billing). Enterprise is a contract: [contact sales](https://up.vocostar.com/contact-sales) or open [a GitHub issue](https://github.com/fullappio/fullrevenue/issues).

## The features<a class="h-anchor" href="#the-features" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-features}
Each feature has a name. A self-hosted licence key lists the names it covers, and `GET /v2/enterprise` lists the names that are on.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Feature</th>
<th>Name</th>
<th>What it does</th>
<th>Guide</th>
</tr>
</thead>
<tbody>
<tr>
<td>Organizations</td>
<td><code>organizations</code></td>
<td>Group projects, members and settings under one organization</td>
<td>This page</td>
</tr>
<tr>
<td>Custom roles</td>
<td><code>custom_roles</code></td>
<td>Roles built from API permissions, for every project or one</td>
<td><a href="#custom-roles">Custom roles</a></td>
</tr>
<tr>
<td>Single sign-on</td>
<td><code>sso</code></td>
<td>SAML 2.0 and OpenID Connect, verified email domains, required SSO</td>
<td><a href="/docs/guides/single-sign-on">Single sign-on</a></td>
</tr>
<tr>
<td>SCIM</td>
<td><code>scim</code></td>
<td>Your identity provider creates, updates and deactivates people and groups</td>
<td><a href="/docs/guides/scim">SCIM</a></td>
</tr>
<tr>
<td>Data location</td>
<td><code>data_location</code></td>
<td>A region (US or EU) recorded on each organization and project. FullRevenue Cloud runs in the US only today, so on Cloud the region is always US</td>
<td><a href="/docs/guides/data-location">Data location</a></td>
</tr>
<tr>
<td>Audit retention</td>
<td><code>audit_retention</code></td>
<td>Keep audit logs 30 days to 10 years, or forever</td>
<td><a href="/docs/guides/audit-retention-and-exports">Audit retention and exports</a></td>
</tr>
<tr>
<td>Compliance exports</td>
<td><code>compliance_exports</code></td>
<td>Signed CSV or JSON files of the audit log and an access review</td>
<td><a href="/docs/guides/audit-retention-and-exports#compliance-exports">Audit retention and exports</a></td>
</tr>
</tbody>
</table></div>

How it compares with RevenueCat:
- **Roles.** RevenueCat has six fixed collaborator roles and no custom roles ([Collaborators](https://www.revenuecat.com/docs/projects/collaborators)). FullRevenue has Admin, Developer and Viewer on every account, and custom roles from Pro up.
- **SSO and SCIM.** RevenueCat offers SSO and SCIM on its Enterprise plan only, through WorkOS ([SSO](https://www.revenuecat.com/docs/projects/sso)). FullRevenue includes single sign-on in Pro, and you set it up in the dashboard.
- **Data location.** RevenueCat stores data in the US ([DPA](https://www.revenuecat.com/dpa)).

## How Cloud decides which features an organization gets<a class="h-anchor" href="#how-cloud-decides-which-features-an-organization-gets" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-cloud-decides-which-features-an-organization-gets}
**An organization gets the features of the best plan among its owners.** If one owner is on Pro, the organization has the Pro features. If one owner is on Enterprise, it has every feature. The plans of admins and members do not count.

- **Creating an organization on Cloud needs Pro or Enterprise.** An account with no plan sees **Start Pro** instead.
- **Features your plan lacks still show in the dashboard,** with a note such as "Custom roles are part of Pro, which costs $0 until your apps make $10,000 a month. Start Pro in Billing." or "SCIM provisioning is part of Enterprise. Contact sales at [https://up.vocostar.com/contact-sales](https://up.vocostar.com/contact-sales)."
- **The API says which plan applies.** On Cloud, organization responses carry `plan` (`none`, `pro` or `enterprise`) and `locked`, the features that plan lacks, each with the plan that has it (for example `{ "feature": "scim", "plan": "enterprise" }`).

### When an organization loses a plan<a class="h-anchor" href="#when-an-organization-loses-a-plan" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-an-organization-loses-a-plan}
This happens when the last owner on Pro or Enterprise cancels, stops paying (Stripe marks the subscription unpaid), leaves or stops being an owner.

- **Projects keep working.** Apps, purchases, webhooks and the API are not affected, and everyone with a built-in role keeps it.
- **The organization becomes read-only.** Its people can still see it, move projects out and delete it, and admins can still delete custom roles, SSO connections, verified domains and SCIM tokens (so a domain can move to another organization). Every other change answers 403 until an owner is back on a plan that has organizations.
- **People with a custom role get no access** until an organization admin gives them a built-in role (Admin, Developer or Viewer). The custom roles are kept.
- **Required SSO is no longer enforced,** so people sign in with a password. People who only ever signed in with SSO have no password; they reset it from the sign-in page.
- **Single sign-on and SCIM settings are kept but switched off.** They work again, unchanged, when an owner is back on a plan that has them.

## Turn it on<a class="h-anchor" href="#turn-it-on" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#turn-it-on}
**Self-hosted.** This works exactly as before. Add the Enterprise licence key to `.env` and pass it to the container. The default `docker-compose.yml` does not pass it, so add a `docker-compose.override.yml`, which Compose reads automatically:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">YAML</span><button type="button" class="copy" aria-label="Copy YAML code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="yaml"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># docker-compose.override.yml</span></span>&#10;<span class="line"><span style="color:var(--code-property)">services</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  fullrevenue</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">    environment</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">      FULLREVENUE_LICENSE_KEY</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-string)"> ${FULLREVENUE_LICENSE_KEY}</span></span></code></pre></div>

Restart the server. The log prints `FullRevenue Enterprise: licensed`. Also set `FULLREVENUE_PUBLIC_URL` to the address people use to open the dashboard; single sign-on needs it ([why](/docs/guides/single-sign-on#before-you-start)). For a licence key, [contact sales](https://up.vocostar.com/contact-sales).

**FullRevenue Cloud Pro.** Open your account menu → **Billing** and click **Start Pro**. Stripe Checkout asks for a card and charges $0 today. Pro costs $0 until your apps make $10,000 a month. See [Cloud billing](/docs/guides/cloud-billing).

**FullRevenue Cloud Enterprise.** [Contact sales](https://up.vocostar.com/contact-sales). When the contract is signed, FullRevenue marks your account as Enterprise. You set no licence key on Cloud.

**Check it.** Open the project switcher menu: **Organization settings** appears when organizations are on. **General** shows the licence or the plan. The API answers `GET /v2/enterprise` with the mode and the features. A self-hosted server with a key answers:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">enterprise</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">mode</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">licensed</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">features</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">organizations</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">custom_roles</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">sso</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">scim</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">data_location</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">audit_retention</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">compliance_exports</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">licensee</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Acme Inc.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">expires_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1822348800000</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">message</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)"> }</span></span></code></pre></div>

On FullRevenue Cloud, `mode` is `cloud`, `plan` is your account's plan, and `features` are the features that plan has:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">enterprise</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">mode</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">cloud</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">features</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">organizations</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">custom_roles</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">sso</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">locked</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [{</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">feature</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">scim</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">enterprise</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">feature</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">data_location</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">enterprise</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">feature</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">audit_retention</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">enterprise</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">feature</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">compliance_exports</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">enterprise</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }],</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">licensee</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">expires_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">message</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> null</span><span style="color:var(--code-punct)"> }</span></span></code></pre></div>

### What the licence key is<a class="h-anchor" href="#what-the-licence-key-is" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-licence-key-is}
- The key looks like `frl1_<payload>.<signature>`. The server checks its Ed25519 signature offline; it never calls home.
- The payload names the licensee, the features (or all of them), when it expires, the number of organizations allowed on the server (or no limit), and whether it is for self-hosted servers, FullRevenue Cloud or both.
- **When the licence expires,** the features keep working for 14 days and the organization pages show a warning. After that they turn off. Password sign-in keeps working. People who only ever signed in with SSO have no password: they reset their password, or you renew the key.
- **A key that fails the check** (wrong format, bad signature, expired more than 14 days ago) turns no feature on. `GET /v2/enterprise` answers `mode: "invalid"` with the reason in `message`.
- **An organization limit:** creating one more organization than the licence allows answers 403.

### Development mode<a class="h-anchor" href="#development-mode" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#development-mode}
`FULLREVENUE_EE_DEV=true` turns every feature on without a key, for development and testing only. Production use needs a licence. The organization pages show a "Development licence" banner. FullRevenue Cloud refuses development mode.

## Organizations<a class="h-anchor" href="#organizations" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#organizations}
An organization owns projects. It holds the members, single sign-on, SCIM, custom roles, the default data location, audit retention, seats and a billing email.

1. Open the project switcher menu and click **Organization settings**.
2. Enter a name and click **Create organization**. You become its owner. On FullRevenue Cloud this needs Pro or Enterprise.
3. Open **Projects** and click **Move a project in**.

### Organization roles<a class="h-anchor" href="#organization-roles" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#organization-roles}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Role</th>
<th>Can do</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Owner</strong></td>
<td>Everything. Only owners change audit retention, seats and the billing email, delete the organization, and make or remove owners</td>
</tr>
<tr>
<td><strong>Admin</strong></td>
<td>Members, projects, custom roles, group role mappings, single sign-on, SCIM, data location, the organization audit log and exports</td>
</tr>
<tr>
<td><strong>Member</strong></td>
<td>See the organization, its members and its projects. Work in the projects they were given</td>
</tr>
</tbody>
</table></div>

- **Owners and admins are Admins of every project in the organization.** Making someone a member again removes that access.
- **An organization always keeps one owner.** The last owner cannot be demoted, removed or deactivated by SCIM.
- **Add a member** with **Members → Add member**. The address must already have a FullRevenue account. New people join through [single sign-on](/docs/guides/single-sign-on), [SCIM](/docs/guides/scim) or a project invite.
- **Removing a member** removes them from every project of the organization, including projects they were added to by hand. Anyone can leave an organization, except its last owner.

### Moving projects in and out<a class="h-anchor" href="#moving-projects-in-and-out" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#moving-projects-in-and-out}
- **Who:** an organization owner or admin who is also an Admin of the project.
- **A project belongs to one organization at a time.** Move it out of the other organization first.
- **Moving in** changes no data. Everyone on the project becomes an organization member, and the organization's owners and admins become project Admins.
- **Moving out** keeps every membership. People with a custom role become Viewers, because the organization's roles no longer apply there.
- **Deleting an organization:** move every project out first. Deleting it also deletes its SSO connections, domains, SCIM tokens, custom roles, mappings and the organization audit log.

### Seats<a class="h-anchor" href="#seats" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#seats}
**Seats used** counts everyone who is an active organization member or a member of one of its projects. **Seats bought** is a number owners record on **General**. FullRevenue counts seats; it does not block anyone when the count goes over.

## Custom roles<a class="h-anchor" href="#custom-roles" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#custom-roles}
A custom role is a list of the same permissions secret API keys use. The server checks it on every request: in the dashboard, through FullRevenue AI and through the API. Built-in roles stay as they are: Admin, Developer and Viewer ([Invite your team](/docs/guides/team#roles)).

1. Open **Organization settings → Roles** and click **New role**.
2. Enter a name (unique in the organization) and a description.
3. Pick the permissions.
4. Pick **Every organization project**, or one project.

### The permissions<a class="h-anchor" href="#the-permissions" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-permissions}
A "Edit" permission includes its "View" permission.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Group</th>
<th>Permissions</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Customers</strong></td>
<td>View customers · Edit customers (attributes, grants, delete) · View subscriptions · Cancel, refund and extend subscriptions · View purchases · Refund purchases and make test purchases · View invoices</td>
</tr>
<tr>
<td><strong>Product catalog</strong></td>
<td>View and edit products · entitlements · offerings, paywalls, web and funnels · packages · in-app currencies · web discounts</td>
</tr>
<tr>
<td><strong>Targeting</strong></td>
<td>View and edit audiences, targeting and experiments</td>
</tr>
<tr>
<td><strong>Charts</strong></td>
<td>View the overview metrics · View charts · Save charts</td>
</tr>
<tr>
<td><strong>Project</strong></td>
<td>View and edit project settings · View and edit apps and store credentials · View and edit webhooks, integrations and exports · View the audit log · View collaborators · View API keys</td>
</tr>
</tbody>
</table></div>

That is 33 permissions. The API names them as API v2 scopes, such as `customer_information:purchases:read_write`; `GET /v2/organizations/{org_id}/scopes` lists them all.

**Creating or revoking secret API keys, inviting people and changing roles stay with the built-in Admin role.** A custom role cannot include `project_configuration:api_keys:read_write`.

Example: a **Support agent** role with View customers, Cancel, refund and extend subscriptions, and Refund purchases can look up a customer and refund them, but cannot change the catalog or the apps.

### Assign a role<a class="h-anchor" href="#assign-a-role" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#assign-a-role}
- **Dashboard:** **Organization settings → Projects**, open the project's menu, click **Members and roles**, then pick the role in the person's row. Organization admins and the project's Admins can do this.
- **API:** `POST /v2/organizations/{org_id}/projects/{project_id}/members/{user_id}` with `{"role": "role_8f2kq0x1m3zv"}`. The role is `admin`, `developer`, `viewer` or a custom role id.
- **From your identity provider:** map a group to a role in a project. See [group role mappings](/docs/guides/scim#group-role-mappings).
- The person must already be on the project: invite them first ([Invite your team](/docs/guides/team)).
- A project always keeps at least one Admin, and the project owner stays an Admin.

### How custom roles show up elsewhere<a class="h-anchor" href="#how-custom-roles-show-up-elsewhere" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-custom-roles-show-up-elsewhere}
- **Project settings → Collaborators** shows **Custom role** in the person's row. Change it in Organization settings, not there.
- **`GET /v2/projects/{project_id}/collaborators`** returns the custom role's id (`role_...`) as the `role`. Built-in roles keep their names (`admin`, `developer`, `read_only`).
- **A refused request** answers 403 `authorization_error`: "Your role in this project (a custom role) does not allow this. Ask a project admin."
- **FullRevenue AI** only reads for someone with a custom role. Each read is still checked against the role.
- **MCP clients connected with OAuth** get a key with only the role's own permissions, and only the reads among them: a role that can view products but not customers gives a key that cannot read customers. A role with none of the permissions an MCP key carries cannot connect that project.
- **Changing a role's permissions** applies on each person's next request.
- **Deleting a role** turns everyone who had it into a Viewer and deletes the group role mappings that gave it.
- **A role the server cannot find** gives no access at all, never more.

## Do it with the API<a class="h-anchor" href="#do-it-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-the-api}
Organization endpoints take a dashboard session (the `fr_session` cookie from `POST /auth/login`). Secret API keys belong to one project and cannot call them. Every endpoint is on [Enterprise API](/docs/api/enterprise).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Task</th>
<th>Request</th>
</tr>
</thead>
<tbody>
<tr>
<td>Licence or Cloud plan, and the features that are on</td>
<td><code>GET /v2/enterprise</code></td>
</tr>
<tr>
<td>List or create organizations</td>
<td><code>GET</code> or <code>POST /v2/organizations</code></td>
</tr>
<tr>
<td>Update an organization</td>
<td><code>POST /v2/organizations/{org_id}</code></td>
</tr>
<tr>
<td>Members</td>
<td><code>GET</code> or <code>POST /v2/organizations/{org_id}/members</code>, <code>POST</code> or <code>DELETE .../members/{user_id}</code></td>
</tr>
<tr>
<td>Move a project in or out</td>
<td><code>POST /v2/organizations/{org_id}/projects</code>, <code>DELETE .../projects/{project_id}</code></td>
</tr>
<tr>
<td>Custom roles</td>
<td><code>GET</code> or <code>POST /v2/organizations/{org_id}/roles</code>, <code>GET</code>, <code>POST</code> or <code>DELETE .../roles/{role_id}</code></td>
</tr>
<tr>
<td>Give someone a role in a project</td>
<td><code>POST /v2/organizations/{org_id}/projects/{project_id}/members/{user_id}</code></td>
</tr>
<tr>
<td>The organization audit log</td>
<td><code>GET /v2/organizations/{org_id}/audit_logs</code></td>
</tr>
</tbody>
</table></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Service level agreement](/docs/guides/sla)
- [High availability](/docs/guides/high-availability)
- [Single sign-on](/docs/guides/single-sign-on)
- [SCIM](/docs/guides/scim)
- [Data location](/docs/guides/data-location)
- [Audit retention and exports](/docs/guides/audit-retention-and-exports)
- [Invite your team](/docs/guides/team)
- [Enterprise API](/docs/api/enterprise)
