+++
title = "Which alert emails does FullRevenue send? | FullRevenue Docs"
description = "Project admins get an email when store notifications fail, a webhook fails 5 times in a row, an integration keeps failing, or Apple or Google rejects the store\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "alerts"
path = "/docs/guides/alerts"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Which alert emails does FullRevenue send? {#which-alert-emails-does-fullrevenue-send}

FullRevenue emails a project's admins when one of four things breaks: **store notifications are failing**, **a webhook keeps failing**, **an integration keeps failing**, or **Apple or Google rejects the app's store credentials**. You get one email when the problem starts, at most one reminder a day while it lasts, and one email when it is fixed. Each email links to the app, webhook or integration page that shows the details.

## The four alerts<a class="h-anchor" href="#the-four-alerts" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-four-alerts}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Alert</th>
<th>When it starts</th>
<th>When it ends</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Store notifications failing</strong></td>
<td>An App Store, Mac App Store or Google Play app's setup health says notifications are <strong>failing</strong>: the newest notification the store really sent could not be processed (for example another bundle ID or package name, or an invalid purchase token). Requests without a valid signature are rejected requests and never raise this alert</td>
<td>The next notification from the store is processed</td>
</tr>
<tr>
<td><strong>Webhook failing</strong></td>
<td>The last 5 delivery attempts to one webhook all failed. Paused webhooks do not alert</td>
<td>A delivery succeeds, or you pause the webhook</td>
</tr>
<tr>
<td><strong>Integration failing</strong></td>
<td>An integration that is on (Amplitude, Segment, Slack and the others) had <strong>10 deliveries in a row fail</strong>, or <strong>more than half of its delivery attempts in the last hour failed</strong> with at least 10 attempts. A delivery fails when it runs out of retries, or at once on an error a retry cannot fix (a 4xx other than 429). Skipped deliveries do not count, and attempts made before you last saved the integration's settings or turned it on do not count either</td>
<td>A delivery succeeds, none has failed since, and a quarter or less of the last hour's attempts failed (fewer than 10 attempts also counts). It also closes when you turn the integration off, or when no rule holds and nothing has failed for 7 days. If it fails again within a day of closing, it reopens without a new email, and the next reminder comes a day after the last one</td>
</tr>
<tr>
<td><strong>Store credentials failing</strong></td>
<td>Apple answers 401 to the app's in-app purchase key, or Google answers 401 or 403 to the service account. This counts on any call: receipt checks, store notifications, the Google Play voided-purchases scan and the dashboard's <strong>Check credentials</strong> button</td>
<td>A check with the store succeeds</td>
</tr>
</tbody>
</table></div>

FullRevenue checks the store credentials of a failing app again every hour, and the credentials of every app once a day. So a fixed key clears the alert within an hour, and a key revoked in App Store Connect or Google Cloud raises one within a day even when no purchase comes in.

Deleting the app, the webhook or the integration closes its alert without a "fixed" email. Turning an integration off closes its alert with an email that says it was turned off.

### Integration failing<a class="h-anchor" href="#integration-failing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#integration-failing}
The email names the integration and the partner, says which rule tripped (for example "The last 10 deliveries failed, one after the other" or "7 of 10 delivery attempts in the last hour failed (70%)"), shows the last error, and links straight to the integration's delivery log, where **Replay failed** sends the failed events again once the settings are fixed. The integration's API object shows the count in `status.failed_deliveries_in_row`. See [Integrations](/docs/guides/integrations#how-every-integration-behaves).

## Who gets them<a class="h-anchor" href="#who-gets-them" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#who-gets-them}
- **Every admin of the project** gets the emails. Developers and Viewers do not. See [roles](/docs/guides/team#roles).
- **Each admin can turn them off** in **Account settings** (`/account`, in the menu under your name): switch off **Email me about problems with my projects**. The setting covers every project you administer.
- **Integration failures have their own switch** under it: **Email me when an integration keeps failing**, on by default. It needs the first switch on.
- **With the API:** `POST /auth/me` with `{"alert_emails": false}` turns them off, and `true` turns them back on. `{"integration_alert_emails": false}` turns off integration failures only. `GET /auth/me` shows the current values in `user.alert_emails` and `user.integration_alert_emails`. See [Update account settings](/docs/api/extensions#update-account-settings).

## How often<a class="h-anchor" href="#how-often" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-often}
- **One email when the alert opens.**
- **At most one reminder every 24 hours** while it stays open.
- **One email when it resolves.**

FullRevenue looks for problems about every minute on FullRevenue Cloud, and every 30 seconds on a self-hosted server.

## On a self-hosted server<a class="h-anchor" href="#on-a-self-hosted-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#on-a-self-hosted-server}
Alert emails need mail settings. Without `FULLREVENUE_SMTP_URL`, each alert email is printed to the server log instead of sent (`docker compose logs fullrevenue`). Set `FULLREVENUE_PUBLIC_URL` so the links in the email point at your dashboard. See [Email](/docs/guides/self-hosting#email).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Why are store notifications not arriving?](/docs/help/store-notifications-not-arriving)
- [Why are webhooks not arriving?](/docs/help/webhooks-not-arriving)
- [Connect the App Store](/docs/guides/app-store) and [Connect Google Play](/docs/guides/google-play)
- [Webhooks](/docs/guides/webhooks)
- [Integrations](/docs/guides/integrations)
