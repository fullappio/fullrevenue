+++
title = "How do I migrate from RevenueCat to FullRevenue? | FullRevenue Docs"
description = "Import your project with the fullrevenue CLI, run both systems side by side with notification forwarding, ship an app update that sets the proxy URL, then cut over."
template = "docs-index.html"
sort_by = "none"

[extra]
section = "migrate"
path = "/docs/migrate"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I migrate from RevenueCat to FullRevenue? {#how-do-i-migrate-from-revenuecat-to-fullrevenue}

Move in four phases: import the project, run both systems side by side, ship an app update that points the SDK at FullRevenue, then cut over. The importer copies your catalog, customers and purchases and keeps your SDK keys, so no customer loses access on switch day. **The importer is the `fullrevenue` CLI on npm**, so `fullrevenue-cli import --from-revenuecat` runs it; see [The importer](/docs/migrate/importer).

<span class="shot stream doc-video"><iframe src="https://customer-fmxk2rh71xv35llp.cloudflarestream.com/25e90e770134f68c17f037fe5650a0d9/iframe?poster=https%3A%2F%2Fup.vocostar.com%2Fvideos%2Ffullrevenue-switch-from-revenuecat.webp&preload=metadata" title="94-second tutorial: switch from RevenueCat to FullRevenue without losing a renewal: import, run both side by side, cut over" loading="lazy" allow="accelerometer; gyroscope; autoplay; encrypted-media; picture-in-picture; fullscreen" allowfullscreen></iframe></span>

*Watch the 1:35 walkthrough, or [on YouTube](https://www.youtube.com/watch?v=Smjskzwwo7o). [Watch page](https://up.vocostar.com/watch/fullrevenue-switch-from-revenuecat).*

## The four phases<a class="h-anchor" href="#the-four-phases" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-four-phases}
1. **Import and set up FullRevenue next to RevenueCat.**
   - Run the [importer](/docs/migrate/importer): catalog, customers, subscriptions, purchases and the public SDK keys.
   - Enter each app's store credentials in FullRevenue (App Store in-app purchase key, Google Play service account). They cannot be exported from RevenueCat.
   - Run the importer again, so it confirms Apple transaction ids and looks up Google purchase tokens with those credentials.
   - Check the result with `import verify`.
2. **Route store notifications through FullRevenue.** Point App Store Server Notifications at FullRevenue and forward them to RevenueCat. For Google Play, add a second Pub/Sub push subscription or forward the same way. Keep acting on RevenueCat's webhooks. See [Dual run](/docs/migrate/dual-run).
3. **Ship the app update.** Set the SDK's proxy URL, turn off signature checks, and call `syncPurchases()` once on first launch. Users still on older versions keep talking to RevenueCat, which stays correct because notifications are forwarded. Keep re-running the importer while they do. See [SDK changes](/docs/migrate/sdk-changes).
4. **Cut over.** When `import verify` shows no differences and few users run old versions, create your webhooks in FullRevenue, turn off RevenueCat's, remove the forwarding URLs, and turn RevenueCat off. See the [cutover checklist](/docs/migrate/cutover-checklist).

## What the importer brings over<a class="h-anchor" href="#what-the-importer-brings-over" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-the-importer-brings-over}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Data</th>
<th>Notes</th>
</tr>
</thead>
<tbody>
<tr>
<td>Apps</td>
<td>Matched by store and bundle id or package name; created if missing</td>
</tr>
<tr>
<td>Public SDK keys (<code>appl_</code>, <code>goog_</code>, ...)</td>
<td>Each app's production key, so app builds you already shipped keep working</td>
</tr>
<tr>
<td>Products, entitlements, offerings, packages</td>
<td>With product attachments, metadata, positions and the current offering</td>
</tr>
<tr>
<td>Customers and aliases</td>
<td>First and last seen dates, platform, country, app version; customers that share an alias merge into one</td>
</tr>
<tr>
<td>Attributes</td>
<td>With their original update times</td>
</tr>
<tr>
<td>Subscriptions</td>
<td>Current period, status, auto-renew, grace period, billing issues, sandbox flag, family sharing, price and every store transaction id</td>
</tr>
<tr>
<td>One-time purchases</td>
<td>Transaction id, date, price, refunds, consumable or not</td>
</tr>
<tr>
<td>Promotional access</td>
<td>As promotional grants for the same entitlements</td>
</tr>
<tr>
<td>Revenue history</td>
<td>One row per store transaction, for charts</td>
</tr>
</tbody>
</table></div>

The import records **no events and sends no webhooks**, so your backend does not see a second copy of every old purchase. Pass `--emit-events` if you want them.

## What it does not bring over<a class="h-anchor" href="#what-it-does-not-bring-over" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-it-does-not-bring-over}
- **Store credentials.** RevenueCat's API does not return them. The import report lists every app that needs them.
- **Paywalls, targeting rules, experiments and virtual currency balances.** FullRevenue has [paywalls](/docs/guides/paywalls) with templates and a visual editor, [targeting and experiments](/docs/guides/targeting-and-experiments) and virtual currencies, but the importer does not copy RevenueCat's. Recreate them in FullRevenue; see [What differs](/docs/migrate/what-differs).
- **Integrations other than webhooks, and the webhooks themselves.** Create webhooks in FullRevenue at cutover.
- **Refunds of subscriptions.** RevenueCat's [API v2](https://www.revenuecat.com/docs/api-v2) subscription object does not show them, so a refunded subscription imports as expired.
- **RevenueCat Billing renewals.** Current access is imported, but those subscriptions keep renewing through RevenueCat.
- **Google Play purchase tokens.** RevenueCat's API gives order ids only. FullRevenue looks the tokens up with your service account, from a CSV you pass, from Google's next renewal notification, or from the app's `syncPurchases()`. Access is kept in the meantime. See [Google Play purchase tokens](/docs/migrate/importer#google-play-purchase-tokens).

## What is tested<a class="h-anchor" href="#what-is-tested" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-tested}
- The importer runs in tests against a fake RevenueCat API, whose responses are checked against RevenueCat's published OpenAPI schemas, and the real FullRevenue server.
- Store notification forwarding was verified: a notification sent to FullRevenue reached the forwarding URL byte for byte.
- A production app has run the dual run since 2026-10-02: FullRevenue processes its live store notifications and forwards each one to RevenueCat. A real App Store sandbox purchase ran end to end on a physical iPhone on 2026-10-02. No real Google Play purchase has run end to end yet; Play handling is tested against a copy of Google's API.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [The importer](/docs/migrate/importer)
- [Dual run](/docs/migrate/dual-run)
- [SDK changes](/docs/migrate/sdk-changes)
- [Cutover checklist](/docs/migrate/cutover-checklist)
- [What differs from RevenueCat](/docs/migrate/what-differs)
- [Connect your app](/docs/getting-started/connect-your-app)
