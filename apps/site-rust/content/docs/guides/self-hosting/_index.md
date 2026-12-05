+++
title = "How do I self-host FullRevenue? | FullRevenue Docs"
description = "io/fullappio/fullrevenue (API plus dashboard) next to Postgres with docker compose. env file, put HTTPS in front, and set FULLREVENUE_SIGNING_KEY if you sign responses."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "self-hosting"
path = "/docs/guides/self-hosting"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I self-host FullRevenue? {#how-do-i-self-host-fullrevenue}

Most apps should use [FullRevenue Cloud](https://up.vocostar.com/signup), which needs no server. This guide is for teams that run their own. The server is AGPL-3.0 and has no billing. Organizations, custom roles, single sign-on and the other `ee/` features need an Enterprise licence key ([FullRevenue Enterprise](/docs/guides/enterprise)).

Clone the repository, copy `.env.example` to `.env`, and run `docker compose up -d`. You get one container that serves the SDK API, the REST API, store notifications and the dashboard on port 8787, next to Postgres 16 with a persistent volume. The server applies database migrations itself when it starts, so upgrades are a pull and a restart.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">git</span><span style="color:var(--code-string)"> clone</span><span style="color:var(--code-string)"> https://github.com/fullappio/fullrevenue.git</span></span>&#10;<span class="line"><span style="color:var(--code-function)">cd</span><span style="color:var(--code-string)"> fullrevenue</span></span>&#10;<span class="line"><span style="color:var(--code-function)">cp</span><span style="color:var(--code-string)"> .env.example</span><span style="color:var(--code-string)"> .env</span><span style="color:var(--code-comment);font-style:italic">          # set POSTGRES_PASSWORD before the first start</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> up</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-comment);font-style:italic">          # pulls ghcr.io/fullappio/fullrevenue and starts FullRevenue and Postgres</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-string)"> http://localhost:8787/v1/health</span><span style="color:var(--code-comment);font-style:italic">        # {"status":"ok"}</span></span></code></pre></div>

Open `http://localhost:8787/login` and sign up. **The first account is the owner.** After that, sign-up is closed to everyone except the addresses you [invite to a project](/docs/guides/team), unless you set `FULLREVENUE_ALLOW_SIGNUP=true`. Set up [email](#email) so password resets, invites and alerts reach people.

The image is [`ghcr.io/fullappio/fullrevenue`](https://github.com/fullappio/fullrevenue/pkgs/container/fullrevenue), built for amd64 and arm64 on every change to `main` and tagged `latest`, by date (`2026.10.03`) and by commit. `docker pull ghcr.io/fullappio/fullrevenue:latest` needs no account. Compose pulls it; set `FULLREVENUE_IMAGE=ghcr.io/fullappio/fullrevenue:2026.10.03` in `.env` to pin a build, and run `docker compose build` to build the same image from the checkout instead.

## What runs<a class="h-anchor" href="#what-runs" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-runs}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Piece</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>fullrevenue</code> container (Node.js 24)</td>
<td>One process: SDK API (<code>/v1</code>), REST API (<code>/v2</code>), dashboard sign-in (<code>/auth</code>), OAuth for MCP clients (<code>/oauth</code>), store notifications (<code>/v1/notifications/...</code>) and the dashboard's web app. A background job runs every 30 seconds: it records expirations, runs the daily Google Play voided-purchase check, re-checks store credentials, sends webhooks and sends <a href="/docs/guides/alerts">alert emails</a></td>
</tr>
<tr>
<td><code>db</code> container (Postgres 16)</td>
<td>Every customer, purchase, event and setting, in the <code>fullrevenue-data</code> volume</td>
</tr>
</tbody>
</table></div>

One container is enough for most apps. To run two or more against the same database, behind a load balancer, see [High availability](/docs/guides/high-availability): migrations and the background job take Postgres locks, so each webhook and email still goes out once. The server answers `GET /healthz` (process alive) and `GET /readyz` (database reachable, not shutting down) for health checks, and finishes requests in flight when it gets SIGTERM.

## Settings<a class="h-anchor" href="#settings" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#settings}
Edit `.env` next to `docker-compose.yml`. Store credentials (Apple keys, Google service accounts) are not environment variables: each app holds its own, set in the dashboard or with the REST API, and the server stores them encrypted (see [Encryption key](#encryption-key)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>Default</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>POSTGRES_PASSWORD</code></td>
<td><code>fullrevenue</code> in Compose</td>
<td>Password of the bundled Postgres. Set it before the first start: it is written into the volume then, and changing it later also needs <code>ALTER USER</code> in Postgres</td>
</tr>
<tr>
<td><code>FULLREVENUE_PORT</code></td>
<td><code>8787</code></td>
<td>Host port for everything</td>
</tr>
<tr>
<td><code>FULLREVENUE_IMAGE</code></td>
<td><code>ghcr.io/fullappio/fullrevenue:latest</code></td>
<td>The server image. Pin a date tag (<code>2026.10.03</code>) or a commit tag so a restart never picks up a newer build than you tested</td>
</tr>
<tr>
<td><code>FULLREVENUE_ALLOW_SIGNUP</code></td>
<td><code>false</code></td>
<td><code>true</code> lets anyone who reaches the dashboard create an account. Invited addresses can always create one</td>
</tr>
<tr>
<td><code>FULLREVENUE_SMTP_URL</code>, <code>FULLREVENUE_MAIL_FROM</code>, <code>FULLREVENUE_MAIL_REPLY_TO</code>, <code>FULLREVENUE_PUBLIC_URL</code></td>
<td>unset</td>
<td>Outgoing email. See <a href="#email">Email</a></td>
</tr>
<tr>
<td><code>FULLREVENUE_SIGNING_KEY</code></td>
<td>unset</td>
<td>Base64 Ed25519 seed. Turns on <a href="/docs/guides/trusted-entitlements">response signing</a>. Not passed through by the default <code>docker-compose.yml</code>; see below</td>
</tr>
<tr>
<td><code>FULLREVENUE_ENCRYPTION_KEY</code></td>
<td>unset</td>
<td>Base64 of 32 random bytes. Encrypts store keys, integration credentials and two-factor secrets. See <a href="#encryption-key">Encryption key</a></td>
</tr>
</tbody>
</table></div>

Inside the container the server reads:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>Default</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>DATABASE_URL</code></td>
<td><code>pglite://./.data/dev</code></td>
<td><code>postgres://user:password@host:5432/db</code> for Postgres (Compose sets it). A <code>pglite://</code> path uses an embedded Postgres on disk, for development only</td>
</tr>
<tr>
<td><code>PORT</code></td>
<td><code>8787</code></td>
<td>Port the server listens on</td>
</tr>
<tr>
<td><code>DASHBOARD_DIST</code></td>
<td>the built dashboard in the image</td>
<td>Folder of the dashboard's built files. If it has no <code>index.html</code>, only the API is served</td>
</tr>
<tr>
<td><code>FULLREVENUE_ALLOW_SIGNUP</code></td>
<td>unset (owner only)</td>
<td>See above</td>
</tr>
<tr>
<td><code>FULLREVENUE_SIGNING_KEY</code></td>
<td>unset</td>
<td>See above</td>
</tr>
<tr>
<td><code>FULLREVENUE_ENCRYPTION_KEY</code></td>
<td>unset</td>
<td>See above</td>
</tr>
<tr>
<td><code>FULLREVENUE_SMTP_URL</code> and the other mail variables</td>
<td>unset</td>
<td>See <a href="#email">Email</a></td>
</tr>
<tr>
<td><code>FULLREVENUE_PAY_URL</code></td>
<td><code>&lt;this server&gt;/pay</code></td>
<td>Where purchase links, funnels and redemption links live. A URL without a path, such as <code>https://pay.example.com</code>, serves them at that host's root. Redemption emails link here, else to <code>FULLREVENUE_PUBLIC_URL</code> + <code>/pay</code>, never to the host a request named. See <a href="/docs/guides/custom-domains">Custom domains</a></td>
</tr>
<tr>
<td><code>FULLREVENUE_CUSTOM_DOMAIN_TARGET</code></td>
<td>the pay host</td>
<td>The host customers' custom domains must CNAME to</td>
</tr>
<tr>
<td><code>FULLREVENUE_LICENSE_KEY</code></td>
<td>unset</td>
<td>Turns on <a href="/docs/guides/enterprise">FullRevenue Enterprise</a> features the key covers. Not passed through by the default <code>docker-compose.yml</code>; add it to <code>docker-compose.override.yml</code> like the signing key</td>
</tr>
<tr>
<td><code>FULLREVENUE_EE_DEV</code></td>
<td>unset</td>
<td><code>true</code> turns on every Enterprise feature for development and testing only (<a href="/docs/guides/enterprise#development-mode">development mode</a>)</td>
</tr>
<tr>
<td><code>FULLREVENUE_INSIGHTS_DIGEST</code></td>
<td>unset</td>
<td><code>on</code> writes and emails the weekly <a href="/docs/guides/growth-insights">growth insights</a> digest with your model key. It needs <a href="#email">email</a>. The one-click opt-out link needs <code>FULLREVENUE_ENCRYPTION_KEY</code> or <code>FULLREVENUE_SIGNING_KEY</code></td>
</tr>
</tbody>
</table></div>

### Set the signing key<a class="h-anchor" href="#set-the-signing-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#set-the-signing-key}
Generate a key once (`pnpm tsx scripts/signing-keygen.ts` in a checkout with `pnpm install` done), add it to `.env`, and pass it to the container with a `docker-compose.override.yml`, which Compose reads automatically:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">YAML</span><button type="button" class="copy" aria-label="Copy YAML code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="yaml"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># docker-compose.override.yml</span></span>&#10;<span class="line"><span style="color:var(--code-property)">services</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">  fullrevenue</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">    environment</span><span style="color:var(--code-punct)">:</span></span>&#10;<span class="line"><span style="color:var(--code-property)">      FULLREVENUE_SIGNING_KEY</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-string)"> ${FULLREVENUE_SIGNING_KEY}</span></span></code></pre></div>

Check it with `curl http://localhost:8787/.well-known/fullrevenue-signing-key`. Stock RevenueCat SDKs still cannot verify these signatures; see [Trusted Entitlements](/docs/guides/trusted-entitlements).

### Encryption key<a class="h-anchor" href="#encryption-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#encryption-key}
Every secret the server keeps is encrypted with AES-256-GCM: the App Store In-App Purchase and App Store Connect `.p8` keys, the Google Play service account JSON, Apple and Amazon shared secrets, Stripe, Paddle, Roku and Galaxy Store keys, integration and data export credentials, and two-factor secrets. The API and the dashboard never return them; they show only whether each one is set.

The key is `FULLREVENUE_ENCRYPTION_KEY` (make one with `openssl rand -base64 32`). Without it the server uses a key derived from `FULLREVENUE_SIGNING_KEY`. With neither, secrets are stored unencrypted in their own column, and encrypted within a minute of a key being set. Keep the key with your database backups but not in them: without it, saved store keys must be entered again.

Upgrading from a version that stored Apple and Google keys unencrypted needs no step: within a minute of starting, the server encrypts them in place. It logs `secrets backfill:` with counts and app ids, never a value.

To rotate the key:

1. Set `FULLREVENUE_ENCRYPTION_KEY` to the new key, a comma, then the old one (`NEW,OLD`), and restart. The first key encrypts; both decrypt. If you used the key derived from the signing key, set only `NEW`: the derived key keeps working while `FULLREVENUE_SIGNING_KEY` is unchanged.
2. Wait until the log shows `secrets backfill:` and then stays quiet (a few minutes). Every secret is now encrypted with the new key.
3. Set `FULLREVENUE_ENCRYPTION_KEY` to `NEW` alone and restart. Rotate `FULLREVENUE_SIGNING_KEY` only after this, since the derived key opens nothing once it changes.

A secret encrypted with a key the server no longer has cannot be read: the app's **Check credentials** says so, and the key must be entered again.

## Email<a class="h-anchor" href="#email" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#email}
FullRevenue sends email for password resets, [team invites](/docs/guides/team) and [alerts](/docs/guides/alerts). A self-hosted server sends it through any SMTP provider (your own mail server, Amazon SES, Postmark, Resend, Mailgun, SendGrid and others). Add these to `.env`; the default `docker-compose.yml` passes them to the container:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-fg)">FULLREVENUE_SMTP_URL</span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)">smtp://user:password@smtp.example.com:587</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">FULLREVENUE_MAIL_FROM</span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)">FullRevenue</span><span style="color:var(--code-fg)"> &#x3C;no-reply@example.com></span></span>&#10;<span class="line"><span style="color:var(--code-string)">FULLREVENUE_MAIL_REPLY_TO=team@example.com</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">FULLREVENUE_PUBLIC_URL</span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)">https://fullrevenue.example.com</span></span></code></pre></div>

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>FULLREVENUE_SMTP_URL</code></td>
<td>The SMTP server. <code>smtp://</code> connects on port 587 and upgrades to TLS with STARTTLS when the server offers it. <code>smtps://</code> uses TLS from the start, on port 465. Write special characters in the user name or password URL-encoded: <code>@</code> is <code>%40</code>, <code>:</code> is <code>%3A</code>, <code>/</code> is <code>%2F</code></td>
</tr>
<tr>
<td><code>FULLREVENUE_MAIL_FROM</code></td>
<td>The sender, as <code>Name &lt;address&gt;</code> or a bare address. Use an address on a domain your SMTP provider may send for (SPF and DKIM set up), or the emails land in spam. Default: <code>FullRevenue &lt;no-reply@localhost&gt;</code>, which most providers reject</td>
</tr>
<tr>
<td><code>FULLREVENUE_MAIL_REPLY_TO</code></td>
<td>Optional. Where replies go</td>
</tr>
<tr>
<td><code>FULLREVENUE_PUBLIC_URL</code></td>
<td>The address people use to open the dashboard, for the links in emails. Unset: links use the address the request came in on (<code>X-Forwarded-Host</code> behind a proxy). Alert emails have no request, so they use the last address the dashboard was opened on since the server started, or <code>http://localhost:8787</code>. Set it for correct alert links</td>
</tr>
</tbody>
</table></div>

**Without `FULLREVENUE_SMTP_URL`, nothing is sent.** Every email, links included, is printed to the server log instead, so you can still copy a reset or invite link:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> logs</span><span style="color:var(--code-string)"> fullrevenue</span></span></code></pre></div>

When the server starts, its log says which it does: `Email: SMTP (FULLREVENUE_SMTP_URL).` or `Email: not configured; emails are printed to this log.` A failed send is logged with the SMTP error and never blocks sign-up, invites or the background job.

## Reset a password without email<a class="h-anchor" href="#reset-a-password-without-email" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#reset-a-password-without-email}
When someone cannot get a reset email, reset the password straight in the database with the `fullrevenue` CLI. It needs `DATABASE_URL`, the server's Postgres:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-fg)">DATABASE_URL</span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)">postgres://fullrevenue:secret@localhost:5432/fullrevenue</span><span style="color:var(--code-function)"> npx</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> admin</span><span style="color:var(--code-string)"> reset-password</span><span style="color:var(--code-string)"> dev@example.com</span></span></code></pre></div>

With Docker Compose, run it inside the server container, which has `DATABASE_URL` set already:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> exec</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> pnpm</span><span style="color:var(--code-constant)"> --filter</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> cli</span><span style="color:var(--code-string)"> admin</span><span style="color:var(--code-string)"> reset-password</span><span style="color:var(--code-string)"> dev@example.com</span></span></code></pre></div>

- **Without `--password`**, the CLI generates a 20-character password and prints it once. Copy it then; it is not stored anywhere readable.
- **`--password <new password>`** sets a password you choose (at least 8 characters).
- **Every session of the user is signed out**, and open reset links stop working.
- **`--database-url <url>`** can replace the `DATABASE_URL` variable.

## Put HTTPS in front<a class="h-anchor" href="#put-https-in-front" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#put-https-in-front}
The App Store and Google Pub/Sub send notifications only to public HTTPS URLs, and apps should never talk to your server over plain HTTP. Put a reverse proxy with TLS in front of port 8787, for example Caddy:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span># Caddyfile</span></span>&#10;<span class="line"><span>fullrevenue.example.com {</span></span>&#10;<span class="line"><span>  reverse_proxy localhost:8787</span></span>&#10;<span class="line"><span>}</span></span></code></pre></div>

FullRevenue builds the notification URLs and the SDK's proxy URL it shows in the dashboard from `X-Forwarded-Host` and `X-Forwarded-Proto`. Caddy, nginx and most load balancers send these; check the app page shows `https://fullrevenue.example.com/v1/notifications/...`. Session cookies get the `Secure` flag when the request URL is HTTPS.

## Use your own Postgres<a class="h-anchor" href="#use-your-own-postgres" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-your-own-postgres}
Point `DATABASE_URL` at any Postgres 16 database and remove the `db` service, or run the server without Docker:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> install</span></span>&#10;<span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-constant)"> --filter</span><span style="color:var(--code-string)"> @revenuedot/dashboard</span><span style="color:var(--code-string)"> build</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">DATABASE_URL</span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-string)">postgres://fullrevenue:secret@db.internal:5432/fullrevenue</span><span style="color:var(--code-function)"> pnpm</span><span style="color:var(--code-constant)"> --filter</span><span style="color:var(--code-string)"> @revenuedot/server</span><span style="color:var(--code-string)"> start</span></span></code></pre></div>

The server creates its tables on the first start. Managed Postgres (RDS, Cloud SQL, Neon, Railway, Supabase) works; the server keeps a pool of 10 connections.

## Local development<a class="h-anchor" href="#local-development" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#local-development}
Without `DATABASE_URL`, `pnpm dev` stores data in an embedded Postgres (PGlite) under `.data/dev`, so you need no database server to try changes:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> install</span></span>&#10;<span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-constant)"> --filter</span><span style="color:var(--code-string)"> @revenuedot/dashboard</span><span style="color:var(--code-string)"> build</span><span style="color:var(--code-comment);font-style:italic">   # optional: without it only the API is served</span></span>&#10;<span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> dev</span><span style="color:var(--code-comment);font-style:italic">                                    # http://localhost:8787, restarts on changes</span></span></code></pre></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Upgrades](/docs/guides/upgrades) and [Backups](/docs/guides/backups)
- [Invite your team](/docs/guides/team) and [Alert emails](/docs/guides/alerts)
- [Going to production](/docs/guides/going-to-production)
- [Quickstart](/docs/getting-started/quickstart)
- [Self-host in 5 minutes](/blog/self-host-fullrevenue-in-5-minutes)
