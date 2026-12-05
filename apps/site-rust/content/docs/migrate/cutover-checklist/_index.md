+++
title = "What is the checklist for cutting over from RevenueCat to FullRevenue?"
description = "The migration steps in order, from creating a FullRevenue Cloud project (or starting your own server) to turning RevenueCat off, as a checklist."
template = "doc-migrate.html"
sort_by = "none"

[extra]
section = "migrate"
slug = "cutover-checklist"
path = "/docs/migrate/cutover-checklist"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What is the checklist for cutting over from RevenueCat to FullRevenue? {#what-is-the-checklist-for-cutting-over-from-revenuecat-to-fullrevenue}

Work through these steps in order. RevenueCat keeps running until the last section, so any step can be paused or undone. `fullrevenue-cli import plan` prints the same steps with your app ids and URLs filled in.

## 1. Set up FullRevenue<a class="h-anchor" href="#1-set-up-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#1-set-up-fullrevenue}
- [ ] Create a FullRevenue Cloud project at [up.vocostar.com/signup](https://up.vocostar.com/signup) and confirm your email. Its API is at `https://up.vocostar.com`. To self-host instead, run a FullRevenue server that the internet can reach over HTTPS; see [Self-hosting](/docs/guides/self-hosting) and [Going to production](/docs/guides/going-to-production). Check: `GET https://up.vocostar.com/v1/health` (or your server's `/v1/health`) returns `{"status":"ok"}`.
- [ ] Create a project, if you have none yet, and a secret key (`sk_...`) on the dashboard's **API keys** page.
- [ ] Create a RevenueCat v2 secret key with read access to project configuration and customer information.
- [ ] Self-hosting only, optional: set `FULLREVENUE_SIGNING_KEY` if you plan to build the FullRevenue SDKs with your own key. See [Trusted Entitlements](/docs/guides/trusted-entitlements).

## 2. Import<a class="h-anchor" href="#2-import" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#2-import}
- [ ] Dry run: `fullrevenue-cli import --from-revenuecat --rc-project proj... --to https://fullrevenue.example.com --dry-run`. It asks for both secret keys. On FullRevenue Cloud, use `--to https://up.vocostar.com`. See [The importer](/docs/migrate/importer#run-it).
- [ ] Import: the same command without `--dry-run`. Re-run it until the report says the pass is complete.
- [ ] Add each app's store credentials in the dashboard: the App Store in-app purchase key, and the Google Play service account with "View financial data". See [Connect the App Store](/docs/guides/app-store) and [Connect Google Play](/docs/guides/google-play).
- [ ] Click **Check credentials** on each app page, so Apple and Google confirm the credentials work.
- [ ] Run the import again, so Apple transaction ids are confirmed and Google purchase tokens are looked up.
- [ ] Optional: pass `--google-tokens tokens.csv` if you have a token export.
- [ ] Check `GET /v2/projects/{project_id}/import/status`: `needs_token_refresh` should be falling. The rest arrive with renewals and `syncPurchases()`.
- [ ] Run `fullrevenue-cli import verify ...`. Fix or explain every difference.

## 3. Run side by side<a class="h-anchor" href="#3-run-side-by-side" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#3-run-side-by-side}
- [ ] For each App Store app, set FullRevenue's forwarding URL to RevenueCat's App Store notification URL. See [Dual run](/docs/migrate/dual-run#forward-app-store-notifications).
- [ ] In App Store Connect, set the production and sandbox Server Notification URLs (version 2) to FullRevenue's `notification_url`.
- [ ] For each Google Play app, add a second Pub/Sub push subscription to FullRevenue's URL, or forward like Apple. See [Dual run](/docs/migrate/dual-run#forward-google-play-notifications).
- [ ] Turn on **Track new purchases from server-to-server notifications** for each store app.
- [ ] Check the app page: notifications show a recent "last received" time, and the last forward shows status 200.
- [ ] Keep acting on RevenueCat's webhooks. If you add a FullRevenue webhook now, point it at an endpoint that only logs.

## 4. Ship the app update<a class="h-anchor" href="#4-ship-the-app-update" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#4-ship-the-app-update}
- [ ] Set the proxy URL before `configure`, and turn signature checks off. Per SDK: [SDK changes](/docs/migrate/sdk-changes).
- [ ] Call `syncPurchases()` once on the first launch after the update.
- [ ] Test the build against FullRevenue with the [Test Store](/docs/guides/test-store) and the stores' sandboxes. See [Sandbox testing](/docs/guides/sandbox-testing).
- [ ] Release the update.
- [ ] Watch the SDK compatibility panel on the **Apps** page and the customer timeline for purchases from the new version.

## 5. Keep both in step<a class="h-anchor" href="#5-keep-both-in-step" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#5-keep-both-in-step}
- [ ] Re-run the import daily while old app versions still call RevenueCat.
- [ ] Run `import verify` after each re-import.
- [ ] Optional: raise the minimum app version, so old versions stop calling RevenueCat sooner.

## 6. Cut over<a class="h-anchor" href="#6-cut-over" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#6-cut-over}
- [ ] `import verify` shows no differences, and few active users run an old version.
- [ ] Create your webhooks in FullRevenue. Save each signing secret (`whsec_...`) and verify signatures. See [Webhooks](/docs/guides/webhooks).
- [ ] Turn off the webhooks in RevenueCat, in the same hour.
- [ ] Remove each forwarding URL: send `"notification_forward_url": null`.
- [ ] Move dashboards, alerts and internal tools to FullRevenue's [REST API v2](/docs/api/rest-v2); it uses the same shapes.
- [ ] Turn RevenueCat off for this project.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Migrate from RevenueCat](/docs/migrate)
- [The importer](/docs/migrate/importer)
- [Dual run](/docs/migrate/dual-run)
- [What differs from RevenueCat](/docs/migrate/what-differs)
