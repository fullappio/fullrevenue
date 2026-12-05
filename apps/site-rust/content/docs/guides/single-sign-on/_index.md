+++
title = "Single sign-on | FullRevenue Docs"
description = "0 or OpenID Connect provider, then optionally require SSO. Owners and contractors keep passwords."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "single-sign-on"
path = "/docs/guides/single-sign-on"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I set up single sign-on for FullRevenue with SAML or OpenID Connect? {#how-do-i-set-up-single-sign-on-for-fullrevenue-with-saml-or-openid-connect}

Single sign-on (SSO) is included with Pro on Cloud, or with an Enterprise licence when self-hosting ([which plan has which feature](/docs/guides/enterprise)). An organization admin does three things in **Organization settings → Single sign-on**:

1. **Verify your email domain** with a DNS TXT record.
2. **Add a connection** to your identity provider (SAML 2.0 or OpenID Connect) and turn it on.
3. **Optionally require SSO** for everyone on your verified domains.

People then click **Continue with SSO** on the sign-in page and enter their work email. FullRevenue sends them to your identity provider and back.

RevenueCat offers SSO only on its Enterprise plan, on request, through WorkOS ([SSO](https://www.revenuecat.com/docs/projects/sso)).

## Before you start<a class="h-anchor" href="#before-you-start" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#before-you-start}
- **On FullRevenue Cloud, Pro or Enterprise** for an owner of the organization. **On a self-hosted server, an Enterprise licence key with the `sso` feature,** or development mode. See [Turn it on](/docs/guides/enterprise#turn-it-on).
- **An organization** with your projects in it ([Organizations](/docs/guides/enterprise#organizations)).
- **Self-hosted servers: set `FULLREVENUE_PUBLIC_URL`** to the address people use to open the dashboard, such as `https://fullrevenue.example.com`. The SAML entity ID, the ACS URL, the OpenID Connect redirect URI and the SCIM base URL are built from it. Without it, FullRevenue builds them from the address of each request (`X-Forwarded-Host` behind a proxy), so they change if someone opens the dashboard under another name, and your identity provider then refuses the sign-in. On FullRevenue Cloud the addresses start with `https://up.vocostar.com`.

## Verify your email domain<a class="h-anchor" href="#verify-your-email-domain" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#verify-your-email-domain}
SSO only signs in addresses on domains your organization verified. This stops an identity provider from signing in as someone else's account.

1. Under **Verified domains**, click **Add domain** and enter the domain, such as `acme.com`.
2. Add the TXT record FullRevenue shows at your DNS provider:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Type</th>
<th>Name</th>
<th>Value</th>
</tr>
</thead>
<tbody>
<tr>
<td>TXT</td>
<td><code>_fullrevenue-sso.acme.com</code></td>
<td><code>fullrevenue-sso-verification=&lt;token&gt;</code></td>
</tr>
</tbody>
</table></div>

3. Click **Check DNS**. FullRevenue looks the record up through Cloudflare's DNS over HTTPS. DNS changes can take a few minutes; you can check up to 10 times a minute.

- **Public mail domains are refused,** such as gmail.com, outlook.com and icloud.com.
- **A domain belongs to one organization.** Once another organization verified it, adding it answers "Another organization verified this domain." An unverified claim by someone else does not block you: add the domain and publish your record.
- **Keep the record.** FullRevenue does not re-check a verified domain on its own. A later failed check leaves it verified.
- **Removing a domain** stops SSO and SSO enforcement for addresses on it.

## Add a SAML connection<a class="h-anchor" href="#add-a-saml-connection" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#add-a-saml-connection}
1. Click **New connection**, pick **SAML 2.0** and give it a name, such as Okta.
2. In your identity provider, create a SAML app with the values below. Open the connection's menu → **Values for your identity provider** to copy them.
3. Back in FullRevenue, paste the identity provider's **metadata XML**, or enter its **entity ID (issuer)**, **single sign-on URL** (HTTP-Redirect binding) and **signing certificate** (PEM). Paste two certificates during a rotation.
4. Turn the connection on, then open **Test sign-in** in a private window.

**The values for your identity provider:**

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Value</th>
<th>What it is</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>ACS URL</strong> (assertion consumer service, single sign-on URL, reply URL)</td>
<td><code>https://&lt;your dashboard&gt;/sso/saml/&lt;connection id&gt;/acs</code></td>
</tr>
<tr>
<td><strong>Entity ID</strong> (audience, identifier)</td>
<td><code>https://&lt;your dashboard&gt;/sso/saml/&lt;connection id&gt;/metadata</code>. This URL also serves FullRevenue's service provider metadata</td>
</tr>
<tr>
<td><strong>NameID</strong></td>
<td>The person's email address (email address format)</td>
</tr>
<tr>
<td><strong>Groups attribute</strong> (optional)</td>
<td>An attribute named <code>groups</code> that lists the person's groups, for <a href="/docs/guides/scim#group-role-mappings">group role mappings</a></td>
</tr>
</tbody>
</table></div>

FullRevenue reads the email from an `email`, `mail` or `emailaddress` attribute (or Microsoft's emailaddress claim), else from the NameID when it is an email address. It reads groups from `groups` or Microsoft's groups claim unless you name another attribute in **Groups attribute**. First and last name come from common attribute names such as `givenname` and `surname`.

### Okta<a class="h-anchor" href="#okta" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#okta}
Create a SAML 2.0 app integration in the Okta Admin Console ([Okta's SAML field reference](https://help.okta.com/en-us/content/topics/apps/aiw-saml-reference.htm)). Put the ACS URL in **Single sign-on URL** and the entity ID in **Audience URI (SP Entity ID)**. Set **Name ID format** to EmailAddress and **Application username format** to Email. To send groups, add a **Group Attribute Statement** named `groups` with a filter that matches the groups you map. Then copy the app's metadata URL contents into FullRevenue, and assign people to the app.

### Microsoft Entra ID<a class="h-anchor" href="#microsoft-entra-id" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#microsoft-entra-id}
Create an enterprise application (non-gallery) and choose SAML ([Microsoft's guide](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/add-application-portal-setup-sso)). In **Basic SAML Configuration**, put the entity ID in **Identifier (Entity ID)** and the ACS URL in **Reply URL (Assertion Consumer Service URL)**. Make the unique user identifier (NameID) the user's email. Download **Federation Metadata XML** and paste it into FullRevenue.

For groups, use **Add a group claim**. Entra sends group object IDs by default, and FullRevenue matches group **names**. To send names, choose **Groups assigned to the application** and the source attribute **Cloud-only group display names**, or `sAMAccountName` for groups synced from Active Directory ([Microsoft's group claims guide](https://learn.microsoft.com/en-us/entra/identity/hybrid/connect/how-to-connect-fed-group-claims)). Otherwise map the object IDs as group names.

### Google Workspace<a class="h-anchor" href="#google-workspace" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-workspace}
In the Admin console, add a custom SAML app ([Google's guide](https://support.google.com/a/answer/6087519)). Download the IdP metadata and paste it into FullRevenue. In the service provider details, put the ACS URL in **ACS URL** and the entity ID in **Entity ID**, set **Name ID format** to EMAIL and **Name ID** to the primary email. To send groups, add a group membership mapping named `groups`. Turn the app on for the people who should use it.

### Sign-in started from the identity provider<a class="h-anchor" href="#sign-in-started-from-the-identity-provider" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sign-in-started-from-the-identity-provider}
**Allow sign-in started from the identity provider** lets people open FullRevenue from their Okta or Entra dashboard. It is **off by default**, and FullRevenue refuses such sign-ins until you turn it on.

Why: a normal sign-in starts in FullRevenue, and FullRevenue only accepts the answer in the browser that started it. A sign-in started at the identity provider has no such start, so FullRevenue cannot tell whether the person in front of the browser asked for it. An attacker could sign a victim's browser into the attacker's own account. Each assertion is still accepted only once. Turn it on only if your people need the app tile.

## Add an OpenID Connect connection<a class="h-anchor" href="#add-an-openid-connect-connection" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#add-an-openid-connect-connection}
1. In your identity provider, register a web application with the redirect URI `https://<your dashboard>/sso/oidc/<connection id>/callback` and the scopes `openid email profile`.
2. Click **New connection**, pick **OpenID Connect**, and enter the **Issuer URL**, **Client ID** and **Client secret**. FullRevenue reads `<issuer>/.well-known/openid-configuration`.
3. To use groups, enter the ID token claim that lists them in **Groups claim**, such as `groups`. Without it, FullRevenue reads no groups.
4. Turn the connection on and open **Test sign-in**.

FullRevenue uses the authorization code flow with PKCE, a state and a nonce. It checks the ID token's signature, issuer, audience, expiry and nonce. The token must carry an `email` claim, and an `email_verified` claim of false is refused. On FullRevenue Cloud the issuer and its endpoints must be public https addresses. The client secret is stored encrypted and never shown again.

## Accounts made at first sign-in<a class="h-anchor" href="#accounts-made-at-first-sign-in" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#accounts-made-at-first-sign-in}
**Create accounts at first sign-in** (just-in-time provisioning) is on for new connections.

- **On:** a person's first SSO sign-in creates their FullRevenue account, with no password and a confirmed email, and makes them an organization member. Someone who already has an account with that address keeps it and joins the organization.
- **An existing account whose email was never confirmed loses its password and sessions** at its first SSO sign-in (or when SCIM creates the person). Anyone could have signed up with that address before you set up SSO, so FullRevenue does not let that sign-up share the account. Owners and admins of your organization keep their passwords. The person can set a new password with **Forgot password** unless you require SSO.
- **Off:** only people who are already organization members can sign in, for example people [SCIM](/docs/guides/scim) created or members you added.
- **Groups:** the groups your identity provider sends are saved at each sign-in, and [group role mappings](/docs/guides/scim#group-role-mappings) give the person their project roles at once.
- **Projects:** a new member sees only the projects their organization role, a group mapping or an invite gives them.

## Require single sign-on<a class="h-anchor" href="#require-single-sign-on" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#require-single-sign-on}
Turn on **Require single sign-on** after you have an enabled connection and a verified domain. Then, for addresses on your verified domains:

- **Password sign-in, sign-up and password reset are refused.** The sign-in page says "Acme Inc. requires single sign-on for @acme.com addresses." and offers **Continue with SSO**. The API answers 403 with `type: "sso_required"` and an `sso_url`.
- **Sessions that did not start with your organization's SSO lose access to its projects.** They get 403: "This project's organization requires single sign-on. Sign out, then sign in with SSO."
- **The same goes for Organization settings.** An admin whose password session started before you required SSO must sign in with SSO to manage the organization, so that session cannot turn the requirement off.
- **MCP clients and FullRevenue AI follow the same rule.** Connecting an MCP client with OAuth needs an SSO session; FullRevenue AI acts with the session of the chat.
- **Owners keep password sign-in.** If your identity provider is down, an owner can still sign in with a password and fix the connection or turn the requirement off.
- **People on other domains keep their passwords,** such as contractors and agencies. FullRevenue only requires SSO for domains you verified. RevenueCat removes every existing collaborator when it turns SSO on ([SSO](https://www.revenuecat.com/docs/projects/sso)).
- **Your last enabled connection** cannot be turned off or deleted while SSO is required.

## What people see when sign-in fails<a class="h-anchor" href="#what-people-see-when-sign-in-fails" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-people-see-when-sign-in-fails}
A failed SSO sign-in goes back to the sign-in page with a message. The exact reason goes to the organization audit log as `sso_sign_in_failed` (never the SAML assertion itself).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Message</th>
<th>Why</th>
<th>What to do</th>
</tr>
</thead>
<tbody>
<tr>
<td>Single sign-on is not set up for this email address.</td>
<td>The domain is not verified, or the organization has no enabled connection</td>
<td>Verify the domain and turn a connection on</td>
</tr>
<tr>
<td>This single sign-on connection is turned off.</td>
<td>The connection is off</td>
<td>Turn it on</td>
</tr>
<tr>
<td>Your email address is not on a domain this organization verified.</td>
<td>The identity provider sent an address on another domain</td>
<td>Verify that domain, or fix the email the identity provider sends</td>
</tr>
<tr>
<td>Ask your administrator to add you to the organization before you sign in with SSO.</td>
<td>Accounts at first sign-in are off and the person is not a member</td>
<td>Add them, provision them with SCIM, or turn on accounts at first sign-in</td>
</tr>
<tr>
<td>Your access to this organization was removed. Ask your administrator.</td>
<td>SCIM deactivated the person</td>
<td>Reactivate them in the identity provider</td>
</tr>
<tr>
<td>This sign-in was started in another browser or has expired. Start it again here.</td>
<td>The answer reached a different browser, or more than 10 minutes passed</td>
<td>Start again from the FullRevenue sign-in page</td>
</tr>
<tr>
<td>Your identity provider did not complete the sign-in.</td>
<td>The identity provider returned an error (OpenID Connect)</td>
<td>Check the app's assignment in the identity provider</td>
</tr>
<tr>
<td>Too many sign-in attempts. Try again in a minute.</td>
<td>More than 30 starts a minute from one IP address</td>
<td>Wait a minute</td>
</tr>
<tr>
<td>Single sign-on failed. Try again, or ask your administrator to check the connection.</td>
<td>Anything else: a bad signature, the wrong audience or entity ID, an expired or reused assertion, IdP-initiated sign-in while it is off, a missing email claim</td>
<td>Read the organization audit log for the reason</td>
</tr>
</tbody>
</table></div>

## Limits<a class="h-anchor" href="#limits" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#limits}
- SAML: no encrypted assertions, no signed sign-in requests and no single logout.
- `/sso/start` uses the organization's oldest enabled connection. Other connections work through their own **Test sign-in** link (`/sso/connections/<id>/start`).
- OpenID Connect: the client authenticates with its secret (`client_secret_basic` or `client_secret_post`), not with a private key JWT.

## Do it with the API<a class="h-anchor" href="#do-it-with-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-the-api}
These take a dashboard session of an organization owner or admin. Details: [Single sign-on API](/docs/api/enterprise#single-sign-on).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Task</th>
<th>Request</th>
</tr>
</thead>
<tbody>
<tr>
<td>List or add connections</td>
<td><code>GET</code> or <code>POST /v2/organizations/{org_id}/sso/connections</code></td>
</tr>
<tr>
<td>Change, turn on or off, or delete a connection</td>
<td><code>POST</code> or <code>DELETE /v2/organizations/{org_id}/sso/connections/{connection_id}</code></td>
</tr>
<tr>
<td>List or add domains</td>
<td><code>GET</code> or <code>POST /v2/organizations/{org_id}/sso/domains</code></td>
</tr>
<tr>
<td>Check a domain's TXT record</td>
<td><code>POST /v2/organizations/{org_id}/sso/domains/{domain}/actions/verify</code></td>
</tr>
<tr>
<td>Remove a domain</td>
<td><code>DELETE /v2/organizations/{org_id}/sso/domains/{domain}</code></td>
</tr>
<tr>
<td>Require SSO</td>
<td><code>POST /v2/organizations/{org_id}</code> with <code>{"sso_enforced": true}</code></td>
</tr>
</tbody>
</table></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [SCIM](/docs/guides/scim): create, update and deactivate people from your identity provider
- [Enterprise](/docs/guides/enterprise): organizations and custom roles
- [Audit retention and exports](/docs/guides/audit-retention-and-exports)
