+++
title = "What should I check before running FullRevenue in production?"
description = "A checklist for a self-hosted FullRevenue with real customers - HTTPS, a real Postgres with backups, store credentials and notifications verified, webhooks tested,\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "going-to-production"
path = "/docs/guides/going-to-production"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What should I check before running FullRevenue in production? {#what-should-i-check-before-running-fullrevenue-in-production}

Work through this list before real customers depend on your server. Run a real sandbox purchase on each store first, and consider a [dual run](/docs/migrate/dual-run) next to your current system.

## Server<a class="h-anchor" href="#server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#server}
- [ ] HTTPS in front of the server, with a certificate that renews itself. See [Self-hosting](/docs/guides/self-hosting#put-https-in-front).
- [ ] A real Postgres (`DATABASE_URL=postgres://...`), not the embedded PGlite.
- [ ] `POSTGRES_PASSWORD` changed from the default before the first start.
- [ ] Daily backups copied off the server, and one test restore done. See [Backups](/docs/guides/backups).
- [ ] One `fullrevenue` container per database.
- [ ] Sign-up closed (`FULLREVENUE_ALLOW_SIGNUP` unset); add teammates with [invites](/docs/guides/team) instead.
- [ ] `FULLREVENUE_SMTP_URL`, `FULLREVENUE_MAIL_FROM` and `FULLREVENUE_PUBLIC_URL` set, and one password reset email received, so resets, invites and [alert emails](/docs/guides/alerts) reach people. See [Email](/docs/guides/self-hosting#email).
- [ ] Uptime monitoring on `GET /v1/health`, and alerts on the container's restarts.
- [ ] `FULLREVENUE_SIGNING_KEY` set and stored in a password manager, if you ship SDK builds that verify responses. See [Trusted Entitlements](/docs/guides/trusted-entitlements).

## Stores<a class="h-anchor" href="#stores" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#stores}
- [ ] Each store app has its credentials, and **Check credentials** says valid: the App Store In-App Purchase key, the Google Play service account.
- [ ] Store notifications arrive: the app's status is **Ready** in the dashboard, or `notification_status: "ready"` in `GET /v2/projects/{project_id}/setup_health`.
- [ ] App Store Connect has FullRevenue's URL as both the Production and Sandbox Server URL, Version 2.
- [ ] Google Play's Pub/Sub topic has a push subscription to FullRevenue, and Play Console's test notification arrived.
- [ ] Every product's `store_identifier` matches the store exactly (Google Play subscriptions as `subscriptionId:basePlanId`), and each product is attached to the right entitlement and package.

## Apps<a class="h-anchor" href="#apps" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#apps}
- [ ] The SDK's proxy URL is your HTTPS URL, set before `configure`.
- [ ] Entitlement verification is `DISABLED` with the stock SDK, or the app uses a fork built with your key.
- [ ] Release builds use the store keys (`appl_`, `goog_`), never a `test_` key.
- [ ] No secret key (`sk_...`) anywhere in an app.

## Your backend<a class="h-anchor" href="#your-backend" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#your-backend}
- [ ] Webhooks verify the `X-RevenueCat-Webhook-Signature` HMAC and deduplicate on `event.id`. See [Webhooks](/docs/guides/webhooks).
- [ ] A test event reached your backend and was answered 200.
- [ ] Secret keys used by your backend have only the permissions they need. See [Authentication](/docs/api/authentication).
- [ ] Failed deliveries are watched: `GET /v2/projects/{project_id}/setup_health` lists failing webhooks.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Cutover checklist for a migration](/docs/migrate/cutover-checklist)
- [Known issues](/docs/help/known-issues)
- [Troubleshooting](/docs/help/troubleshooting)
