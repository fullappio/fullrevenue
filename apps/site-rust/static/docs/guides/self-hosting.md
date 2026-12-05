---
title: "How do I self-host FullRevenue?"
description: "Run the published image ghcr.io/fullappio/fullrevenue (API plus dashboard) next to Postgres with docker compose. Configure it with a .env file, put HTTPS in front, and set FULLREVENUE_SIGNING_KEY if you sign responses."
url: https://up.vocostar.com/docs/guides/self-hosting
---

# How do I self-host FullRevenue?

Most apps should use [FullRevenue Cloud](https://up.vocostar.com/signup), which needs no server. This guide is for teams that run their own. The server is AGPL-3.0 and has no billing. Organizations, custom roles, single sign-on and the other `ee/` features need an Enterprise licence key ([FullRevenue Enterprise](https://up.vocostar.com/docs/guides/enterprise.md)).

Clone the repository, copy `.env.example` to `.env`, and run `docker compose up -d`. You get one container that serves the SDK API, the REST API, store notifications and the dashboard on port 8787, next to Postgres 16 with a persistent volume. The server applies database migrations itself when it starts, so upgrades are a pull and a restart.

```bash
git clone https://github.com/fullappio/fullrevenue.git
cd fullrevenue
cp .env.example .env          # set POSTGRES_PASSWORD before the first start
docker compose up -d          # pulls ghcr.io/fullappio/fullrevenue and starts FullRevenue and Postgres
curl http://localhost:8787/v1/health        # {"status":"ok"}
```

Open `http://localhost:8787/login` and sign up. **The first account is the owner.** After that, sign-up is closed to everyone except the addresses you [invite to a project](https://up.vocostar.com/docs/guides/team.md), unless you set `FULLREVENUE_ALLOW_SIGNUP=true`. Set up [email](#email) so password resets, invites and alerts reach people.

The image is [`ghcr.io/fullappio/fullrevenue`](https://github.com/fullappio/fullrevenue/pkgs/container/fullrevenue), built for amd64 and arm64 on every change to `main` and tagged `latest`, by date (`2026.10.03`) and by commit. `docker pull ghcr.io/fullappio/fullrevenue:latest` needs no account. Compose pulls it; set `FULLREVENUE_IMAGE=ghcr.io/fullappio/fullrevenue:2026.10.03` in `.env` to pin a build, and run `docker compose build` to build the same image from the checkout instead.

## What runs
| Piece | What it does |
|---|---|
| `fullrevenue` container (Node.js 24) | One process: SDK API (`/v1`), REST API (`/v2`), dashboard sign-in (`/auth`), OAuth for MCP clients (`/oauth`), store notifications (`/v1/notifications/...`) and the dashboard's web app. A background job runs every 30 seconds: it records expirations, runs the daily Google Play voided-purchase check, re-checks store credentials, sends webhooks and sends [alert emails](https://up.vocostar.com/docs/guides/alerts.md) |
| `db` container (Postgres 16) | Every customer, purchase, event and setting, in the `fullrevenue-data` volume |

One container is enough for most apps. To run two or more against the same database, behind a load balancer, see [High availability](https://up.vocostar.com/docs/guides/high-availability.md): migrations and the background job take Postgres locks, so each webhook and email still goes out once. The server answers `GET /healthz` (process alive) and `GET /readyz` (database reachable, not shutting down) for health checks, and finishes requests in flight when it gets SIGTERM.

## Settings
Edit `.env` next to `docker-compose.yml`. Store credentials (Apple keys, Google service accounts) are not environment variables: each app holds its own, set in the dashboard or with the REST API, and the server stores them encrypted (see [Encryption key](#encryption-key)).

| Variable | Default | What it does |
|---|---|---|
| `POSTGRES_PASSWORD` | `fullrevenue` in Compose | Password of the bundled Postgres. Set it before the first start: it is written into the volume then, and changing it later also needs `ALTER USER` in Postgres |
| `FULLREVENUE_PORT` | `8787` | Host port for everything |
| `FULLREVENUE_IMAGE` | `ghcr.io/fullappio/fullrevenue:latest` | The server image. Pin a date tag (`2026.10.03`) or a commit tag so a restart never picks up a newer build than you tested |
| `FULLREVENUE_ALLOW_SIGNUP` | `false` | `true` lets anyone who reaches the dashboard create an account. Invited addresses can always create one |
| `FULLREVENUE_SMTP_URL`, `FULLREVENUE_MAIL_FROM`, `FULLREVENUE_MAIL_REPLY_TO`, `FULLREVENUE_PUBLIC_URL` | unset | Outgoing email. See [Email](#email) |
| `FULLREVENUE_SIGNING_KEY` | unset | Base64 Ed25519 seed. Turns on [response signing](https://up.vocostar.com/docs/guides/trusted-entitlements.md). Not passed through by the default `docker-compose.yml`; see below |
| `FULLREVENUE_ENCRYPTION_KEY` | unset | Base64 of 32 random bytes. Encrypts store keys, integration credentials and two-factor secrets. See [Encryption key](#encryption-key) |

Inside the container the server reads:

| Variable | Default | What it does |
|---|---|---|
| `DATABASE_URL` | `pglite://./.data/dev` | `postgres://user:password@host:5432/db` for Postgres (Compose sets it). A `pglite://` path uses an embedded Postgres on disk, for development only |
| `PORT` | `8787` | Port the server listens on |
| `DASHBOARD_DIST` | the built dashboard in the image | Folder of the dashboard's built files. If it has no `index.html`, only the API is served |
| `FULLREVENUE_ALLOW_SIGNUP` | unset (owner only) | See above |
| `FULLREVENUE_SIGNING_KEY` | unset | See above |
| `FULLREVENUE_ENCRYPTION_KEY` | unset | See above |
| `FULLREVENUE_SMTP_URL` and the other mail variables | unset | See [Email](#email) |
| `FULLREVENUE_PAY_URL` | `<this server>/pay` | Where purchase links, funnels and redemption links live. A URL without a path, such as `https://pay.example.com`, serves them at that host's root. Redemption emails link here, else to `FULLREVENUE_PUBLIC_URL` + `/pay`, never to the host a request named. See [Custom domains](https://up.vocostar.com/docs/guides/custom-domains.md) |
| `FULLREVENUE_CUSTOM_DOMAIN_TARGET` | the pay host | The host customers' custom domains must CNAME to |
| `FULLREVENUE_LICENSE_KEY` | unset | Turns on [FullRevenue Enterprise](https://up.vocostar.com/docs/guides/enterprise.md) features the key covers. Not passed through by the default `docker-compose.yml`; add it to `docker-compose.override.yml` like the signing key |
| `FULLREVENUE_EE_DEV` | unset | `true` turns on every Enterprise feature for development and testing only ([development mode](https://up.vocostar.com/docs/guides/enterprise.md#development-mode)) |
| `FULLREVENUE_INSIGHTS_DIGEST` | unset | `on` writes and emails the weekly [growth insights](https://up.vocostar.com/docs/guides/growth-insights.md) digest with your model key. It needs [email](#email). The one-click opt-out link needs `FULLREVENUE_ENCRYPTION_KEY` or `FULLREVENUE_SIGNING_KEY` |

### Set the signing key
Generate a key once (`pnpm tsx scripts/signing-keygen.ts` in a checkout with `pnpm install` done), add it to `.env`, and pass it to the container with a `docker-compose.override.yml`, which Compose reads automatically:

```yaml
# docker-compose.override.yml
services:
  fullrevenue:
    environment:
      FULLREVENUE_SIGNING_KEY: ${FULLREVENUE_SIGNING_KEY}
```

Check it with `curl http://localhost:8787/.well-known/fullrevenue-signing-key`. Stock RevenueCat SDKs still cannot verify these signatures; see [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).

### Encryption key
Every secret the server keeps is encrypted with AES-256-GCM: the App Store In-App Purchase and App Store Connect `.p8` keys, the Google Play service account JSON, Apple and Amazon shared secrets, Stripe, Paddle, Roku and Galaxy Store keys, integration and data export credentials, and two-factor secrets. The API and the dashboard never return them; they show only whether each one is set.

The key is `FULLREVENUE_ENCRYPTION_KEY` (make one with `openssl rand -base64 32`). Without it the server uses a key derived from `FULLREVENUE_SIGNING_KEY`. With neither, secrets are stored unencrypted in their own column, and encrypted within a minute of a key being set. Keep the key with your database backups but not in them: without it, saved store keys must be entered again.

Upgrading from a version that stored Apple and Google keys unencrypted needs no step: within a minute of starting, the server encrypts them in place. It logs `secrets backfill:` with counts and app ids, never a value.

To rotate the key:

1. Set `FULLREVENUE_ENCRYPTION_KEY` to the new key, a comma, then the old one (`NEW,OLD`), and restart. The first key encrypts; both decrypt. If you used the key derived from the signing key, set only `NEW`: the derived key keeps working while `FULLREVENUE_SIGNING_KEY` is unchanged.
2. Wait until the log shows `secrets backfill:` and then stays quiet (a few minutes). Every secret is now encrypted with the new key.
3. Set `FULLREVENUE_ENCRYPTION_KEY` to `NEW` alone and restart. Rotate `FULLREVENUE_SIGNING_KEY` only after this, since the derived key opens nothing once it changes.

A secret encrypted with a key the server no longer has cannot be read: the app's **Check credentials** says so, and the key must be entered again.

## Email
FullRevenue sends email for password resets, [team invites](https://up.vocostar.com/docs/guides/team.md) and [alerts](https://up.vocostar.com/docs/guides/alerts.md). A self-hosted server sends it through any SMTP provider (your own mail server, Amazon SES, Postmark, Resend, Mailgun, SendGrid and others). Add these to `.env`; the default `docker-compose.yml` passes them to the container:

```bash
FULLREVENUE_SMTP_URL=smtp://user:password@smtp.example.com:587
FULLREVENUE_MAIL_FROM=FullRevenue <no-reply@example.com>
FULLREVENUE_MAIL_REPLY_TO=team@example.com
FULLREVENUE_PUBLIC_URL=https://fullrevenue.example.com
```

| Variable | What it does |
|---|---|
| `FULLREVENUE_SMTP_URL` | The SMTP server. `smtp://` connects on port 587 and upgrades to TLS with STARTTLS when the server offers it. `smtps://` uses TLS from the start, on port 465. Write special characters in the user name or password URL-encoded: `@` is `%40`, `:` is `%3A`, `/` is `%2F` |
| `FULLREVENUE_MAIL_FROM` | The sender, as `Name <address>` or a bare address. Use an address on a domain your SMTP provider may send for (SPF and DKIM set up), or the emails land in spam. Default: `FullRevenue <no-reply@localhost>`, which most providers reject |
| `FULLREVENUE_MAIL_REPLY_TO` | Optional. Where replies go |
| `FULLREVENUE_PUBLIC_URL` | The address people use to open the dashboard, for the links in emails. Unset: links use the address the request came in on (`X-Forwarded-Host` behind a proxy). Alert emails have no request, so they use the last address the dashboard was opened on since the server started, or `http://localhost:8787`. Set it for correct alert links |

**Without `FULLREVENUE_SMTP_URL`, nothing is sent.** Every email, links included, is printed to the server log instead, so you can still copy a reset or invite link:

```bash
docker compose logs fullrevenue
```

When the server starts, its log says which it does: `Email: SMTP (FULLREVENUE_SMTP_URL).` or `Email: not configured; emails are printed to this log.` A failed send is logged with the SMTP error and never blocks sign-up, invites or the background job.

## Reset a password without email
When someone cannot get a reset email, reset the password straight in the database with the `fullrevenue` CLI. It needs `DATABASE_URL`, the server's Postgres:

```bash
DATABASE_URL=postgres://fullrevenue:secret@localhost:5432/fullrevenue fullrevenue-cli admin reset-password dev@example.com
```

With Docker Compose, run it inside the server container, which has `DATABASE_URL` set already:

```bash
docker compose exec fullrevenue pnpm --filter fullrevenue cli admin reset-password dev@example.com
```

- **Without `--password`**, the CLI generates a 20-character password and prints it once. Copy it then; it is not stored anywhere readable.
- **`--password <new password>`** sets a password you choose (at least 8 characters).
- **Every session of the user is signed out**, and open reset links stop working.
- **`--database-url <url>`** can replace the `DATABASE_URL` variable.

## Put HTTPS in front
The App Store and Google Pub/Sub send notifications only to public HTTPS URLs, and apps should never talk to your server over plain HTTP. Put a reverse proxy with TLS in front of port 8787, for example Caddy:

```text
# Caddyfile
fullrevenue.example.com {
  reverse_proxy localhost:8787
}
```

FullRevenue builds the notification URLs and the SDK's proxy URL it shows in the dashboard from `X-Forwarded-Host` and `X-Forwarded-Proto`. Caddy, nginx and most load balancers send these; check the app page shows `https://fullrevenue.example.com/v1/notifications/...`. Session cookies get the `Secure` flag when the request URL is HTTPS.

## Use your own Postgres
Point `DATABASE_URL` at any Postgres 16 database and remove the `db` service, or run the server without Docker:

```bash
pnpm install
pnpm --filter @revenuedot/dashboard build
DATABASE_URL=postgres://fullrevenue:secret@db.internal:5432/fullrevenue pnpm --filter @revenuedot/server start
```

The server creates its tables on the first start. Managed Postgres (RDS, Cloud SQL, Neon, Railway, Supabase) works; the server keeps a pool of 10 connections.

## Local development
Without `DATABASE_URL`, `pnpm dev` stores data in an embedded Postgres (PGlite) under `.data/dev`, so you need no database server to try changes:

```bash
pnpm install
pnpm --filter @revenuedot/dashboard build   # optional: without it only the API is served
pnpm dev                                    # http://localhost:8787, restarts on changes
```

## Related
- [Upgrades](https://up.vocostar.com/docs/guides/upgrades.md) and [Backups](https://up.vocostar.com/docs/guides/backups.md)
- [Invite your team](https://up.vocostar.com/docs/guides/team.md) and [Alert emails](https://up.vocostar.com/docs/guides/alerts.md)
- [Going to production](https://up.vocostar.com/docs/guides/going-to-production.md)
- [Quickstart](https://up.vocostar.com/docs/getting-started/quickstart.md)
- [Self-host in 5 minutes](https://up.vocostar.com/blog/self-host-fullrevenue-in-5-minutes.md)
