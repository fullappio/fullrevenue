+++
title = "Auth | FullRevenue Docs"
description = "FullRevenue Auth (beta) checks your identity provider's ID token, signs the user in as their app user ID with logIn semantics, and returns a token your app uses to\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "auth"
path = "/docs/guides/auth"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I sign users in with Firebase or OpenID Connect and link them to their purchases? {#how-do-i-sign-users-in-with-firebase-or-openid-connect-and-link-them-to-their-purchases}

Turn on **Auth** in the dashboard, add your identity provider, and have your app send FullRevenue the ID token it already gets when the user signs in. FullRevenue verifies the token with the provider's published keys, signs the user in as their app user ID, moves purchases made before sign-in to them (like `logIn`), and returns an access token. With that token the app reads its own customer info, attributes and balances. You do not need a backend to call `logIn` safely, and nobody can sign in as someone else by changing an app user ID in the app.

Auth is in beta. It works with Firebase Authentication and with any OpenID Connect provider: Auth0, Clerk, Supabase, Amazon Cognito, Okta, Keycloak, Google (`https://accounts.google.com`) and Sign in with Apple (`https://appleid.apple.com`).

## Providers<a class="h-anchor" href="#providers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#providers}

1. Open **Auth** in the sidebar and switch **Auth is on for this project**.
2. Click **Add provider**.
   - **Firebase:** enter the Firebase project ID (Firebase console → Project settings → General). FullRevenue accepts tokens whose `iss` is `https://securetoken.google.com/<project id>` and whose `aud` is the project ID, signed with Google's published keys.
   - **OpenID Connect:** enter the **issuer** exactly as your tokens' `iss` claim (Auth0's ends with a slash), the **audiences** (the client IDs in `aud`), and optionally a JWKS URL. Without one, FullRevenue reads `jwks_uri` from `<issuer>/.well-known/openid-configuration`.
3. Choose how a user becomes an app user ID: the claim (`sub` by default, which never changes) and an optional prefix such as `firebase:`. A user who signed in once keeps their app user ID even if you change this later. The mapped ID must be 1 to 100 characters and must not start with `$RCAnonymousID:`; a token that maps to such an ID is refused.
4. Use **Test a token** with an ID token from your app. It runs every check and shows the app user ID it would sign in as, without signing anyone in.

What FullRevenue checks on every sign-in: the signature (RS256/384/512, PS256/384/512, ES256/384 or EdDSA; never `none` or HMAC), the issuer, the audience, that `exp` is in the future and `nbf`, `iat` and Firebase's `auth_time` are not (60 seconds of leeway), a subject of at most 255 characters, and a token of at most 16 KB. Keys are fetched over https from public addresses only (on FullRevenue Cloud), never through a redirect, and cached for as long as the provider says (5 minutes to 24 hours). A new key ID makes FullRevenue fetch the keys again, at most once a minute. If the provider is down, keys already fetched keep working.

**Anonymous sign-in.** With **Allow anonymous sign-in** on, `method: "anonymous"` (no ID token) creates an anonymous app user ID and signs it in. Leave it off unless you want every install to get tokens.

## Sign in from your app<a class="h-anchor" href="#sign-in-from-your-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#sign-in-from-your-app}

Call `POST /v1/auth/login` with your app's **public SDK key** (never a secret key) and the provider's ID token. Pass the app user ID the app used before sign-in as `link_to_id`: when it is anonymous (`$RCAnonymousID:…`), its purchases move to the signed-in user, exactly like `Purchases.logIn`.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-string)"> https://up.vocostar.com/v1/auth/login</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PUBLIC_SDK_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"method":"firebase","id_token":"</span><span style="color:var(--code-punct)">'"$</span><span style="color:var(--code-string)">FIREBASE_ID_TOKEN</span><span style="color:var(--code-punct)">"'</span><span style="color:var(--code-string)">","link_to_id":"$RCAnonymousID:9f3c1a0e2b7d4c5a8e6f1b2d3c4a5e6f"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">access_token</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">eyJhbGciOiJFZERTQSIsInR5cCI6ImF0K2p3dCJ9.…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">refresh_token</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">frrf_9b0c…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">id_token</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">scope</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">openid offline_access</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">expires_in</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 3600</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">token_type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Bearer</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

- The **access token** lasts one hour and speaks for one app user ID of one app. Send it as `Authorization: Bearer` to the `/v1/customer/*` paths. Its `rc.app_user_id` claim is the app user ID.
- **Refresh** before it expires with `POST /v1/auth/token` and `{"grant_type":"refresh_token","refresh_token":"frrf_…"}`. The refresh token lasts 30 days and is replaced on every refresh. Presenting a replaced refresh token again counts as theft: the whole session ends, so refresh once at a time and keep only the newest token. Refreshing stops working when Auth, the session's provider or (for anonymous sessions) anonymous sign-in is turned off.
- **Sign out** with `POST /v1/auth/revoke` and `{"token":"frrf_…","token_type_hint":"refresh_token"}`. The session and every access token it issued stop working at once. A refresh token ends its session whatever `token_type_hint` says; an access token alone stops only that token.

Use `firebase` for Firebase tokens and `oidc` for any OpenID Connect provider (`google`, `apple` and `facebook` are accepted as names for OpenID Connect providers too). Errors use the SDK's format: `401` with code `7224` for a token that fails a check, `403` with `7224` when Auth is off or no provider fits, `503` when the provider's keys cannot be loaded (retry).

The same calls also answer at `/auth/login`, `/auth/token` and `/auth/revoke` in the wire format of the RevenueCat SDKs' token login ([iOS](https://github.com/RevenueCat/purchases-ios/blob/main/Sources/Networking/Operations/TokenOperations.swift), [Android](https://github.com/RevenueCat/purchases-android/blob/main/purchases/src/main/kotlin/com/revenuecat/purchases/common/networking/TokenManager.kt)). That mode is internal to the SDKs today, so most apps call `/v1/auth/*` directly as above.

## Attributes<a class="h-anchor" href="#attributes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#attributes}

With the access token, the app reads what belongs to its user without a backend:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Call</th>
<th>Answer</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>GET /v1/customer</code></td>
<td>Customer info: entitlements, subscriptions, purchases</td>
</tr>
<tr>
<td><code>GET /v1/customer/attributes</code></td>
<td>The attributes the SDK or your server set, such as <code>$displayName</code> or your own keys</td>
</tr>
<tr>
<td><code>POST /v1/customer/attributes</code></td>
<td>Set attributes</td>
</tr>
<tr>
<td><code>GET /v1/customer/virtual_currencies</code></td>
<td>In-app currency balances</td>
</tr>
<tr>
<td><code>POST /v1/customer/virtual_currencies/spend</code></td>
<td>Spend currency (all or nothing, never below zero)</td>
</tr>
<tr>
<td><code>GET /v1/customer/offerings</code></td>
<td>The offerings this user should see</td>
</tr>
</tbody>
</table></div>

Attributes can hold an email address or a phone number, so a public SDK key alone cannot read them: `GET /v1/subscribers/{app_user_id}/attributes` needs this user's access token or a secret key.

## Backend<a class="h-anchor" href="#backend" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#backend}

Your backend can look a user up by the provider's user ID (a Firebase uid, an Auth0 `sub`) and read their balances and entitlements with a secret key:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-string)"> https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/auth/identities/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROVIDER_ID</span><span style="color:var(--code-string)">/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">FIREBASE_UID </span><span style="color:var(--code-constant)">\</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">auth_identity</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">provider_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">idp_4f1c9a2b7e3d</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">subject</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Xk2f9QpL0aZ</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">app_user_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Xk2f9QpL0aZ</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">logins</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 12</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">last_login_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1790894800000</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">created_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1790800000000</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">customer_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Xk2f9QpL0aZ</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">active_entitlements</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [{</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">lookup_key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">pro</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">expires_at</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 1793486800000</span><span style="color:var(--code-punct)"> }],</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">virtual_currencies</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">GEMS</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">balance</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 40</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Gems</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">code</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">GEMS</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

- `GET /v2/projects/{project_id}/auth/identities` lists sign-ins, newest first, filtered by `provider_id`, `subject` or `app_user_id`.
- `DELETE /v2/projects/{project_id}/auth/identities/{provider_id}/{subject}` unlinks an identity and signs it out everywhere.
- To trust a FullRevenue `id_token` in your backend, verify it with the key at `GET /.well-known/jwks.json` (Ed25519, `alg: EdDSA`) and check `iss` (your FullRevenue server) and `aud` (your app's ID).

## Good to know<a class="h-anchor" href="#good-to-know" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#good-to-know}

- [Blocked](/docs/guides/project-settings#blocked-customers) app user IDs can still sign in, but they get no entitlements.
- Deleting a provider signs out everyone who signed in through it. App user IDs, purchases and balances stay.
- Self-hosted servers sign tokens with a key derived from `FULLREVENUE_SIGNING_KEY` (or `FULLREVENUE_ENCRYPTION_KEY`). Without either, sign-in answers 503. Self-hosted servers may also use identity providers on their own network; FullRevenue Cloud only calls public https addresses.
- Every change to providers, settings and identities is in the [audit log](/docs/guides/project-settings).
