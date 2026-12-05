+++
title = "Audit retention and exports | FullRevenue Docs"
description = "Owners set audit retention from 30 days to 10 years, or forever; an hourly job deletes older entries."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "audit-retention-and-exports"
path = "/docs/guides/audit-retention-and-exports"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How long does FullRevenue keep audit logs, and how do I export signed copies? {#how-long-does-fullrevenue-keep-audit-logs-and-how-do-i-export-signed-copies}

**A self-hosted server keeps audit logs forever unless an organization sets a retention. FullRevenue Cloud keeps them 90 days on Pro and on accounts with no plan.** With [FullRevenue Enterprise](/docs/guides/enterprise), an organization owner picks how long to keep them, from 30 days to 10 years, or forever (the default for Enterprise organizations). Organization admins download the audit log and an **access review** as CSV or JSON files, **signed with Ed25519** so an auditor can prove a file came from your server unchanged.

RevenueCat keeps a per-project audit log with a CSV export and publishes no retention period ([Audit logs](https://www.revenuecat.com/docs/dashboard-and-metrics/audit-logs)).

## Two audit logs<a class="h-anchor" href="#two-audit-logs" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#two-audit-logs}
- **Project audit logs** record changes in one project. They are in the open-source build: **Project settings → Audit logs**, or `GET /v2/projects/{project_id}/audit_logs`.
- **The organization audit log** records organization changes. Open **Organization settings → Audit log**. Only owners and admins see it.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Kind</th>
<th>Actions in the organization log</th>
</tr>
</thead>
<tbody>
<tr>
<td>Organization</td>
<td><code>organization_created</code>, <code>organization_updated</code></td>
</tr>
<tr>
<td>Members</td>
<td><code>member_added</code>, <code>member_role_changed</code>, <code>member_removed</code></td>
</tr>
<tr>
<td>Projects</td>
<td><code>project_added</code>, <code>project_removed</code>, <code>project_region_changed</code>, <code>project_role_changed</code></td>
</tr>
<tr>
<td>Custom roles and mappings</td>
<td><code>role_created</code>, <code>role_updated</code>, <code>role_deleted</code>, <code>role_mapping_saved</code>, <code>role_mapping_deleted</code></td>
</tr>
<tr>
<td>Single sign-on</td>
<td><code>sso_connection_created</code>, <code>sso_connection_updated</code>, <code>sso_connection_deleted</code>, <code>sso_domain_added</code>, <code>sso_domain_verified</code>, <code>sso_domain_removed</code>, <code>sso_sign_in</code>, <code>sso_sign_in_failed</code></td>
</tr>
<tr>
<td>SCIM</td>
<td><code>scim_token_created</code>, <code>scim_token_revoked</code>, <code>scim_user_created</code>, <code>scim_user_updated</code>, <code>scim_user_deactivated</code>, <code>scim_user_reactivated</code>, <code>scim_user_deleted</code>, <code>scim_group_created</code>, <code>scim_group_updated</code>, <code>scim_group_deleted</code></td>
</tr>
<tr>
<td>Compliance</td>
<td><code>audit_logs_purged</code>, <code>compliance_export_created</code></td>
</tr>
</tbody>
</table></div>

Each entry has who did it (a user, a SCIM token, an SSO connection or the system), the target, details and the time. Failed SSO sign-ins keep the reason, never the SAML assertion.

## Retention<a class="h-anchor" href="#retention" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#retention}
1. Open **Organization settings → Audit log**.
2. Under **Retention**, pick **Keep forever** (the default), 90 days, 1 year, 2, 3, 5, 7 or 10 years.

- **Only owners change retention,** because a shorter retention deletes history for good. The API takes any whole number of days from 30 to 3,650, or `null` for forever.
- **It covers the organization log and the audit logs of every project in the organization.** On a self-hosted server, projects outside an organization keep their logs forever.
- **On FullRevenue Cloud Pro, and on accounts with no plan,** the hourly job deletes project and organization audit log entries older than 90 days. Enterprise organizations choose their own retention ([which plan has which feature](/docs/guides/enterprise)).
- **An hourly job deletes older entries,** up to 5,000 rows a run. When more are left, it runs again a minute later until it has caught up. Each run that deletes something adds an `audit_logs_purged` entry with the number of rows and the cut-off date.
- Shortening retention in the dashboard asks you to confirm first.

## Compliance exports<a class="h-anchor" href="#compliance-exports" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#compliance-exports}
Open **Organization settings → Compliance exports**, pick **CSV** or **JSON**, and download:

- **Audit log:** every entry of the organization log and of its projects' logs, oldest first, with the actor's email. The API can limit it to a time range.
- **Access review:** one row per person per organization project: their organization role, project role and role name, the permissions it grants, how they got it (by hand, the organization role, or a group mapping), whether they have a password, their last SSO sign-in, and whether SCIM manages them and they are active. Organization members without project access get a row too.

**Limits and safety**
- **Up to 200,000 rows per file.** More answers 400 "choose a shorter date range"; split the audit log by `start_time` and `end_time`.
- **CSV cells that start with `=`, `+`, `-`, `@`, a tab or a carriage return get a leading `'`,** so a spreadsheet does not run them as formulas.
- **Every download is in the organization audit log** as `compliance_export_created`, with its SHA-256.
- Organization owners and admins can export.

## Check a signature<a class="h-anchor" href="#check-a-signature" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#check-a-signature}
Each file comes with three response headers:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Header</th>
<th>Value</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>X-FullRevenue-Signature</code></td>
<td><code>ed25519=&lt;base64 signature&gt;</code> over the exact bytes of the file</td>
</tr>
<tr>
<td><code>X-FullRevenue-Content-SHA256</code></td>
<td>The file's SHA-256, in hex</td>
</tr>
<tr>
<td><code>X-FullRevenue-Key-Id</code></td>
<td>The first 16 hex characters of the SHA-256 of the public key</td>
</tr>
</tbody>
</table></div>

The dashboard shows the SHA-256 and the signature after a download. Give auditors the **public key** from **Compliance exports → Signing key**, or from `GET /v2/organizations/{org_id}/exports/public_key`. It is a raw 32-byte Ed25519 key in base64.

**With Node.js 20 or newer:**

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JavaScript</span><button type="button" class="copy" aria-label="Copy JavaScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="js"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// node verify.mjs &#x3C;file> &#x3C;signature without "ed25519="></span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> readFileSync </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">node:fs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-fg)"> createPublicKey</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> verify </span><span style="color:var(--code-punct)">}</span><span style="color:var(--code-keyword)"> from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">node:crypto</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> raw </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> Buffer</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">from</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">&#x3C;public key base64></span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">base64</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">const</span><span style="color:var(--code-fg)"> key </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> createPublicKey</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-property)"> key</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Buffer</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">concat</span><span style="color:var(--code-punct)">([</span><span style="color:var(--code-fg)">Buffer</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">from</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">302a300506032b6570032100</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">hex</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">),</span><span style="color:var(--code-fg)"> raw</span><span style="color:var(--code-punct)">]),</span><span style="color:var(--code-property)"> format</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">der</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-property)"> type</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">spki</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">console</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">log</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">verify</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-constant)">null</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-function)"> readFileSync</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">argv</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-constant)">2</span><span style="color:var(--code-punct)">]),</span><span style="color:var(--code-fg)"> key</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-fg)"> Buffer</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">from</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-fg)">process</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-property)">argv</span><span style="color:var(--code-punct)">[</span><span style="color:var(--code-constant)">3</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">base64</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">))</span><span style="color:var(--code-punct)"> ?</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">valid</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> :</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">INVALID</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">);</span></span></code></pre></div>

**With OpenSSL 3:**

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># public.pem: the raw key wrapped in the Ed25519 SubjectPublicKeyInfo header</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-function)"> printf</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">302a300506032b6570032100</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> |</span><span style="color:var(--code-function)"> xxd</span><span style="color:var(--code-constant)"> -r</span><span style="color:var(--code-constant)"> -p</span><span style="color:var(--code-punct)">;</span><span style="color:var(--code-function)"> echo</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">&#x3C;public key base64></span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> |</span><span style="color:var(--code-function)"> base64</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)">;</span><span style="color:var(--code-punct)"> }</span><span style="color:var(--code-punct)"> ></span><span style="color:var(--code-fg)"> public.der</span></span>&#10;<span class="line"><span style="color:var(--code-function)">openssl</span><span style="color:var(--code-string)"> pkey</span><span style="color:var(--code-constant)"> -pubin</span><span style="color:var(--code-constant)"> -inform</span><span style="color:var(--code-string)"> DER</span><span style="color:var(--code-constant)"> -in</span><span style="color:var(--code-string)"> public.der</span><span style="color:var(--code-constant)"> -out</span><span style="color:var(--code-string)"> public.pem</span></span>&#10;<span class="line"><span style="color:var(--code-function)">echo</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">&#x3C;signature base64></span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-punct)"> |</span><span style="color:var(--code-function)"> base64</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)"> ></span><span style="color:var(--code-string)"> file.sig</span></span>&#10;<span class="line"><span style="color:var(--code-function)">openssl</span><span style="color:var(--code-string)"> pkeyutl</span><span style="color:var(--code-constant)"> -verify</span><span style="color:var(--code-constant)"> -pubin</span><span style="color:var(--code-constant)"> -inkey</span><span style="color:var(--code-string)"> public.pem</span><span style="color:var(--code-constant)"> -rawin</span><span style="color:var(--code-constant)"> -in</span><span style="color:var(--code-string)"> fullrevenue-audit-logs.csv</span><span style="color:var(--code-constant)"> -sigfile</span><span style="color:var(--code-string)"> file.sig</span></span></code></pre></div>

`Signature Verified Successfully` means the file is unchanged. Any edit, even one byte or a line ending, makes the check fail.

**Where the key comes from.** FullRevenue derives the export signing key from `FULLREVENUE_SIGNING_KEY`, or from `FULLREVENUE_ENCRYPTION_KEY` when there is no signing key. It is never the key that signs SDK responses, so neither can sign for the other. A self-hosted server with neither variable exports unsigned files and says **Not signing**. The key stays the same as long as the variable does.

## Do it with the API<a class="h-anchor" href="#do-it-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-the-api}
Dashboard session. Details: [Enterprise API](/docs/api/enterprise#compliance-exports).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Task</th>
<th>Request</th>
</tr>
</thead>
<tbody>
<tr>
<td>Set retention (owners)</td>
<td><code>POST /v2/organizations/{org_id}</code> with <code>{"audit_retention_days": 365}</code> (<code>null</code> keeps forever)</td>
</tr>
<tr>
<td>Read the organization log</td>
<td><code>GET /v2/organizations/{org_id}/audit_logs?start_time=...&amp;end_time=...</code></td>
</tr>
<tr>
<td>Download the audit log</td>
<td><code>GET /v2/organizations/{org_id}/exports/audit_logs?format=csv&amp;start_time=...&amp;end_time=...</code></td>
</tr>
<tr>
<td>Download the access review</td>
<td><code>GET /v2/organizations/{org_id}/exports/access_review?format=json</code></td>
</tr>
<tr>
<td>The public key</td>
<td><code>GET /v2/organizations/{org_id}/exports/public_key</code></td>
</tr>
</tbody>
</table></div>

Times are epoch milliseconds: `start_time` is inclusive, `end_time` exclusive.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Enterprise](/docs/guides/enterprise)
- [Single sign-on](/docs/guides/single-sign-on)
- [SCIM](/docs/guides/scim)
- [Project settings](/docs/guides/project-settings)
