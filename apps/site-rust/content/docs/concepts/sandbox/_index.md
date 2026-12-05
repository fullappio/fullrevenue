+++
title = "How does FullRevenue keep sandbox purchases apart from real ones?"
description = "Every purchase carries an environment, sandbox or production, taken from the store."
template = "doc-page.html"
sort_by = "none"

[extra]
section = "concepts"
slug = "sandbox"
path = "/docs/concepts/sandbox"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How does FullRevenue keep sandbox purchases apart from real ones? {#how-does-fullrevenue-keep-sandbox-purchases-apart-from-real-ones}

Every purchase and every event carries an **environment**: `sandbox` or `production`. FullRevenue takes it from the store, so you never set it yourself. Sandbox purchases unlock entitlements exactly like real ones, but metrics count production only by default, and each webhook chooses which environment it receives.

## Where sandbox purchases come from<a class="h-anchor" href="#where-sandbox-purchases-come-from" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#where-sandbox-purchases-come-from}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Source</th>
<th>Environment</th>
</tr>
</thead>
<tbody>
<tr>
<td>App Store sandbox accounts and TestFlight</td>
<td><code>sandbox</code> (from Apple's signed transaction)</td>
</tr>
<tr>
<td>StoreKit testing in Xcode</td>
<td><code>sandbox</code>, accepted only when the app has the StoreKit test certificate (<code>xcode_certificate</code>)</td>
</tr>
<tr>
<td>Google Play license testers and test tracks</td>
<td><code>sandbox</code> (Google's test purchase flag)</td>
</tr>
<tr>
<td>The FullRevenue <a href="/docs/guides/test-store">Test Store</a> (<code>test_</code> keys)</td>
<td>always <code>sandbox</code></td>
</tr>
<tr>
<td>Real purchases</td>
<td><code>production</code></td>
</tr>
</tbody>
</table></div>

## What changes with the environment<a class="h-anchor" href="#what-changes-with-the-environment" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-changes-with-the-environment}
- **Customer info:** each subscription has `is_sandbox`. Entitlements do not care about the environment.
- **Webhooks:** `event.environment` is `SANDBOX` or `PRODUCTION`. A webhook with `environment: "production"` receives only real events; `null` receives both. Use a separate webhook URL for sandbox while you develop.
- **Metrics:** `GET /v2/projects/{project_id}/metrics/overview` counts production. Add `?environment=sandbox` to see test purchases (a FullRevenue extension).
- **REST API v2:** subscriptions and purchases have `environment`, and customer lists of subscriptions, purchases and events accept `?environment=`.
- **Restores:** a project can use a different transfer behaviour for sandbox purchases (`sandbox_transfer_behavior`). See [who owns a restored purchase](/docs/concepts/customers-and-app-user-ids#who-owns-a-restored-purchase).
- **Store notifications:** App Store Connect has one production URL and one sandbox URL. Point both at the same FullRevenue notification URL; each notification says its environment.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Test Store](/docs/guides/test-store)
- [Test with App Store sandbox and Google Play testers](/docs/guides/sandbox-testing)
- [How do I test purchases without real money?](/docs/help/test-sandbox-purchases)
