+++
title = "How do I provision FullRevenue users and groups with SCIM? | FullRevenue"
description = "Create a SCIM token, paste it and the base URL into Okta or Microsoft Entra ID, and map identity provider groups to project roles."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "scim"
path = "/docs/guides/scim"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I provision FullRevenue users and groups with SCIM? {#how-do-i-provision-fullrevenue-users-and-groups-with-scim}

SCIM is part of [FullRevenue Enterprise](/docs/guides/enterprise), on Cloud and self-hosted. Pro includes single sign-on; SCIM needs Enterprise. Your identity provider creates people in your FullRevenue organization, keeps their details current, pushes groups, and deactivates people when they leave. **Group role mappings** turn those groups into project roles. Deactivating someone removes their access to the organization's projects and signs them out at once.

FullRevenue follows SCIM 2.0 ([RFC 7643](https://datatracker.ietf.org/doc/html/rfc7643), [RFC 7644](https://datatracker.ietf.org/doc/html/rfc7644)) and accepts the request forms Okta and Microsoft Entra ID send. RevenueCat offers SCIM only on its Enterprise plan, through WorkOS ([SSO](https://www.revenuecat.com/docs/projects/sso)).

## Before you start<a class="h-anchor" href="#before-you-start" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#before-you-start}
- **On FullRevenue Cloud, Enterprise** for an owner of the organization. **On a self-hosted server, an Enterprise licence key with the `scim` feature,** or development mode ([Turn it on](/docs/guides/enterprise#turn-it-on)).
- **A verified email domain.** SCIM only creates people whose email is on a domain your organization verified ([Verify your email domain](/docs/guides/single-sign-on#verify-your-email-domain)). Anyone else is refused, so an identity provider can never take over someone else's account.
- **Single sign-on,** so the people SCIM creates can sign in. They get no password ([Single sign-on](/docs/guides/single-sign-on)).
- **Self-hosted servers: set `FULLREVENUE_PUBLIC_URL`,** or the base URL shown in the dashboard follows whatever address you opened it on.

## Create a token<a class="h-anchor" href="#create-a-token" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#create-a-token}
1. Open **Organization settings → SCIM provisioning** and click **New token**.
2. Name it after the identity provider, such as Okta.
3. Copy the **SCIM base URL** and the **bearer token**. The token is shown only this once.

- **The base URL** is `https://<your dashboard>/scim/v2`; on FullRevenue Cloud, `https://up.vocostar.com/scim/v2`.
- **The token** starts with `rdscim_`. It works only on the SCIM service, for this one organization. FullRevenue stores only its SHA-256 hash.
- **Revoke** a token from its row. Requests with it answer 401 at once. The list shows each token's first characters and when it was last used.

## Okta<a class="h-anchor" href="#okta" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#okta}
Turn on SCIM provisioning in the app integration you use for single sign-on ([Okta's guide](https://help.okta.com/en-us/content/topics/apps/apps_app_integration_wizard_scim.htm)):

1. Set **SCIM connector base URL** to the base URL.
2. Set the unique identifier field for users to `userName`.
3. Choose **Push New Users**, **Push Profile Updates** and **Push Groups**.
4. Choose the **HTTP Header** authentication mode and paste the token.
5. Under **To App**, turn on **Create Users**, **Update User Attributes** and **Deactivate Users** ([Okta's SCIM settings](https://developer.okta.com/docs/guides/scim-provisioning-integration-connect/main/)).
6. Assign people to the app, and push the groups you want to map.

## Microsoft Entra ID<a class="h-anchor" href="#microsoft-entra-id" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#microsoft-entra-id}
Open the enterprise application you use for single sign-on, then **Provisioning** ([Microsoft's guide](https://learn.microsoft.com/en-us/entra/identity/app-provisioning/use-scim-to-provision-users-and-groups)):

1. Put the base URL in **Tenant URL** and the token in **Secret Token**.
2. Click **Test Connection**. Entra looks up a user that does not exist; FullRevenue answers with an empty list.
3. Assign users and groups to the application. Entra provisions only assigned users and groups.
4. Start provisioning. Entra syncs about every 40 minutes after its first cycle.

## What SCIM does to people<a class="h-anchor" href="#what-scim-does-to-people" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-scim-does-to-people}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Identity provider does</th>
<th>FullRevenue does</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Creates a user</strong></td>
<td>Links the FullRevenue account with that email, or creates one without a password. The person becomes an active organization member, and their group role mappings apply</td>
</tr>
<tr>
<td><strong>Updates a user</strong></td>
<td>Saves the new details. A new email must also be on a verified domain. The account's own email changes only when the new address is free and the old one is on your verified domains</td>
</tr>
<tr>
<td><strong>Deactivates a user</strong> (<code>active: false</code>) or <strong>deletes</strong> them</td>
<td>Deprovisions them, below</td>
</tr>
<tr>
<td><strong>Reactivates a user</strong></td>
<td>Makes them an active member again and restores the access their groups give. Their email must be on a verified domain</td>
</tr>
<tr>
<td><strong>Creates, renames or changes a group</strong></td>
<td>Saves it and re-applies the role mappings of everyone who joined or left (everyone in it, after a rename)</td>
</tr>
<tr>
<td><strong>Deletes a group</strong></td>
<td>Removes the access its mappings gave</td>
</tr>
</tbody>
</table></div>

**Which email counts:** the primary address, else the work address, else the first one, else `userName` when it is an email address.

### Deprovisioning<a class="h-anchor" href="#deprovisioning" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#deprovisioning}
When the identity provider deactivates or deletes someone:

- **They lose every membership in the organization's projects,** including memberships added by hand.
- **Every session they have ends at once.** They are signed out of FullRevenue everywhere.
- **They cannot get back in.** SSO sign-in answers "Your access to this organization was removed." The organization's projects answer 404, even if someone adds them to a project by hand later.
- **Their account and the audit history stay.** Deleting the SCIM user does not delete the FullRevenue account.
- **Project API keys stay.** Secret API keys belong to the project, not to a person, including the keys MCP clients got through OAuth (named after the client, such as "OAuth: Claude"). Revoke the ones the person made under **API keys** in each project.
- **The organization's last owner cannot be deactivated.** SCIM answers 400; make someone else an owner first.
- Deactivation works even after you removed the person's email domain.

## Group role mappings<a class="h-anchor" href="#group-role-mappings" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#group-role-mappings}
A mapping says: people in this group get this role in this project.

1. Open **Organization settings → SCIM provisioning** and click **Map a group**.
2. Pick or type the group name, the project and the role: Admin, Developer, Viewer or a [custom role](/docs/guides/enterprise#custom-roles).
3. Save. FullRevenue applies it to every member of the organization at once.

- **Groups come from SCIM and from single sign-on.** FullRevenue matches the name against SCIM group names and against the groups attribute or claim of each person's last SSO sign-in. Case does not matter.
- **One mapping per group and project.** Saving the same group and project again replaces the role.
- **Highest role wins.** Someone in several mapped groups gets the highest role for each project: Admin, then Developer, then custom roles (the one with more permissions first), then Viewer.
- **Organization owners and admins are always Admins** of every organization project, whatever their groups say.
- **Roles set by hand stay.** A mapping never changes a membership someone added by hand (an invite, for example), or a role someone set in **Organization settings → Projects → Members and roles**, while the person is active. A role changed in **Project settings → Collaborators** on a membership a mapping made goes back to the mapped role the next time mappings apply (a group change, a mapping change or an SSO sign-in).
- **Mappings clean up after themselves.** When a mapping no longer applies (the person left the group, or you deleted the mapping), the membership it made is removed or lowered.

## What the SCIM service supports<a class="h-anchor" href="#what-the-scim-service-supports" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-scim-service-supports}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Endpoint</th>
<th>Methods</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>/ServiceProviderConfig</code>, <code>/ResourceTypes</code>, <code>/Schemas</code></td>
<td>GET</td>
</tr>
<tr>
<td><code>/Users</code></td>
<td>GET (list and filter), POST</td>
</tr>
<tr>
<td><code>/Users/{id}</code></td>
<td>GET, PUT, PATCH, DELETE</td>
</tr>
<tr>
<td><code>/Groups</code></td>
<td>GET (list and filter), POST</td>
</tr>
<tr>
<td><code>/Groups/{id}</code></td>
<td>GET, PUT, PATCH, DELETE</td>
</tr>
</tbody>
</table></div>

- **Filters:** `eq`, `ne`, `co`, `sw`, `ew`, `pr`, `gt`, `ge`, `lt`, `le`, with `and`, `or`, `not` and parentheses, and value paths such as `emails[type eq "work"].value`. Attribute names and operators ignore case.
- **Paging:** `startIndex` starts at 1; `count` is 100 by default and at most 200.
- **`attributes` and `excludedAttributes`** pick the returned attributes. `excludedAttributes=members` skips group members.
- **PATCH:** `add`, `replace` and `remove`, with or without a path. Okta's `replace` without a path, Entra's capitalised operations (`Replace`), `"False"` and `"True"` strings, and dotted keys such as `name.givenName` all work.
- **ETags:** every resource has a version. `If-Match` with an old version answers 412; `If-None-Match` with the current one answers 304.
- **Users** keep the attributes you send, such as `phoneNumbers`, `title` and the enterprise extension (`department`, `manager` and so on), and return them.
- **Errors** are RFC 7644 bodies with `application/scim+json`, such as `{"schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"], "status": "409", "scimType": "uniqueness", "detail": "..."}`. A `userName` or group name that is taken answers 409.

### Not supported<a class="h-anchor" href="#not-supported" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#not-supported}
- **Bulk** (`/Bulk`) and **`/Me`**: 404.
- **Sorting** (`sortBy`).
- **Passwords:** `password` is ignored; SCIM-created accounts sign in with SSO.
- **Nested groups:** a group member that is a group is refused. Add its users instead.
- Bodies over 1 MB, and groups over 50,000 members.
- Filters run in memory, which suits up to tens of thousands of users per organization.

## Do it with the API<a class="h-anchor" href="#do-it-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-the-api}
Token and group endpoints take a dashboard session of an organization owner or admin. The SCIM service takes the token. Details: [SCIM API](/docs/api/enterprise#scim-20).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Task</th>
<th>Request</th>
</tr>
</thead>
<tbody>
<tr>
<td>List or create tokens</td>
<td><code>GET</code> or <code>POST /v2/organizations/{org_id}/scim/tokens</code></td>
</tr>
<tr>
<td>Revoke a token</td>
<td><code>DELETE /v2/organizations/{org_id}/scim/tokens/{token_id}</code></td>
</tr>
<tr>
<td>Groups the identity provider pushed</td>
<td><code>GET /v2/organizations/{org_id}/scim/groups</code></td>
</tr>
<tr>
<td>List or add role mappings</td>
<td><code>GET</code> or <code>POST /v2/organizations/{org_id}/role_mappings</code></td>
</tr>
<tr>
<td>Delete a role mapping</td>
<td><code>DELETE /v2/organizations/{org_id}/role_mappings/{mapping_id}</code></td>
</tr>
</tbody>
</table></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Single sign-on](/docs/guides/single-sign-on)
- [Enterprise](/docs/guides/enterprise): organizations and custom roles
- [Audit retention and exports](/docs/guides/audit-retention-and-exports): every SCIM change is in the organization audit log
