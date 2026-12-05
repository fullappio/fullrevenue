+++
title = "How do I invite my team to a FullRevenue project? | FullRevenue Docs"
description = "Project admins invite people by email with the Admin, Developer or Viewer role. The link lasts 7 days."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "team"
path = "/docs/guides/team"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I invite my team to a FullRevenue project? {#how-do-i-invite-my-team-to-a-fullrevenue-project}

Open **Project settings → Collaborators** and click **Invite**. Enter the person's email address, pick a role and send. They get an email with a link that works for 7 days. Only project admins can invite, change roles and remove people. Everyone in a project is a **member** with one role in that project; a person can have a different role in each project.

## Roles<a class="h-anchor" href="#roles" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#roles}
The roles follow RevenueCat's collaborator roles ([Collaborators](https://www.revenuecat.com/docs/projects/collaborators)). FullRevenue has three of them today.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Role</th>
<th>Can do</th>
<th>Cannot do</th>
<th>Name in API v2</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Admin</strong></td>
<td>Everything: apps, store credentials, products, entitlements, offerings, customers, webhooks, secret API keys, invites, members, deleting the project</td>
<td>Nothing is off limits</td>
<td><code>admin</code></td>
</tr>
<tr>
<td><strong>Developer</strong></td>
<td>Read everything. Edit apps, store credentials, the catalog, customers, webhooks and project settings</td>
<td>Create or revoke secret API keys, invite people, change roles, remove other members, delete the project</td>
<td><code>developer</code></td>
</tr>
<tr>
<td><strong>Viewer</strong></td>
<td>Read everything the dashboard shows</td>
<td>Change anything</td>
<td><code>read_only</code> (RevenueCat's "View Only")</td>
</tr>
</tbody>
</table></div>

`GET /v2/projects/{project_id}/collaborators` answers with RevenueCat's role names, so the Viewer role comes back as `read_only`. Requests that set a role take `admin`, `developer` or `viewer`.

**Custom roles** (for example a support agent who can refund but not edit the catalog) are included with Pro on Cloud, or with an Enterprise licence when self-hosting ([Custom roles](/docs/guides/enterprise#custom-roles)). A member with one shows **Custom role** in Collaborators, and the API returns the role's id (`role_...`). Single sign-on comes with the same plans ([Single sign-on](/docs/guides/single-sign-on)); SCIM needs Enterprise ([SCIM](/docs/guides/scim)).

## Invite someone<a class="h-anchor" href="#invite-someone" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#invite-someone}
1. Open **Project settings → Collaborators** and click **Invite**.
2. Enter the email address and pick **Admin**, **Developer** or **Viewer**.
3. Click **Send invite**. The invite shows under **Pending invites** until the person accepts it.

- **The link lasts 7 days.** An expired invite stays in the list, so you can send it again.
- **Resend** sends a new link that lasts another 7 days. The old link stops working.
- **Revoke** makes the link stop working at once. You can invite the same address again later.
- **Inviting an address that already has a pending invite** replaces it: the new role applies, and only the newest link works.
- **Inviting someone who is already a member** fails with a message that they are already in the project.
- **A project can send 50 invites a day**, resends included. After that, try again the next day.
- **On FullRevenue Cloud, you need a confirmed email address to invite people.** A banner at the top of the dashboard offers a new confirmation email if you lost the first one. Self-hosted servers treat every account as confirmed.

If the dashboard says the invite was saved but the email could not be sent, the mail server refused it. Fix the mail settings, then click **Resend**. On a self-hosted server without email, the invite link is printed to the server log; see [Email](/docs/guides/self-hosting#email).

## Accept an invite<a class="h-anchor" href="#accept-an-invite" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#accept-an-invite}
The link in the email opens the invite page. It shows the project, the role and who invited you.

- **You already have an account:** sign in with the invited address and click **Accept invite**. If you are signed in with another address, sign out and sign in with the invited one. If you are already a member of the project, you keep your current role.
- **You are new:** create an account on the invite page. The email address is fixed to the invited one, and it counts as confirmed, so you get no confirmation email. You join the project instead of getting an empty one.

A self-hosted server closes sign-up after the first account (the owner). An invite still lets the invited address create an account. Nobody else can sign up unless the server runs with `FULLREVENUE_ALLOW_SIGNUP=true`.

## Change a role, remove a member, or leave<a class="h-anchor" href="#change-a-role-remove-a-member-or-leave" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#change-a-role-remove-a-member-or-leave}
- **Change a role:** admins pick a new role in the member's row.
- **Remove a member:** admins open the member's menu and click **Remove from project**. The person loses access at once.
- **Leave a project:** any member can open their own menu and click **Leave project**.
- **A project always keeps at least one admin.** The last admin cannot be demoted, removed or leave. Make someone else an admin first, or delete the project.

## Do it with the API<a class="h-anchor" href="#do-it-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-the-api}
These are FullRevenue extensions. They need a dashboard session (the `fr_session` cookie from `POST /auth/login`); secret API keys cannot manage members. See [Members and invites](/docs/api/extensions#members-and-invites) for request and response details.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Task</th>
<th>Request</th>
</tr>
</thead>
<tbody>
<tr>
<td>List members</td>
<td><code>GET /v2/projects/{project_id}/collaborators</code></td>
</tr>
<tr>
<td>List pending and expired invites</td>
<td><code>GET /v2/projects/{project_id}/invites</code></td>
</tr>
<tr>
<td>Invite by email</td>
<td><code>POST /v2/projects/{project_id}/invites</code> with <code>{"email": "sam@example.com", "role": "developer"}</code></td>
</tr>
<tr>
<td>Resend an invite</td>
<td><code>POST /v2/projects/{project_id}/invites/{invite_id}/actions/resend</code></td>
</tr>
<tr>
<td>Revoke an invite</td>
<td><code>DELETE /v2/projects/{project_id}/invites/{invite_id}</code></td>
</tr>
<tr>
<td>Change a member's role</td>
<td><code>POST /v2/projects/{project_id}/collaborators/{user_id}</code> with <code>{"role": "viewer"}</code></td>
</tr>
<tr>
<td>Remove a member, or leave (your own <code>user_id</code>)</td>
<td><code>DELETE /v2/projects/{project_id}/collaborators/{user_id}</code></td>
</tr>
<tr>
<td>Look up an invite from its link</td>
<td><code>GET /auth/invites/{token}</code> (no session)</td>
</tr>
<tr>
<td>Accept as an existing user</td>
<td><code>POST /auth/invites/{token}/accept</code></td>
</tr>
<tr>
<td>Sign up from an invite</td>
<td><code>POST /auth/signup</code> with <code>invite_token</code></td>
</tr>
</tbody>
</table></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Alert emails](/docs/guides/alerts): what admins get told when something breaks
- [Self-hosting: Email](/docs/guides/self-hosting#email)
- [Projects, apps and API keys](/docs/concepts/projects-and-apps)
- [Enterprise](/docs/guides/enterprise): organizations, custom roles, single sign-on and SCIM
