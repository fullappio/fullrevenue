+++
title = "How do I handle support requests from the Customer Center?"
description = "Customer Center tickets reach your support inbox with the customer's subscription details."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "support-integrations"
path = "/docs/guides/support-integrations"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I handle support requests from the Customer Center? {#how-do-i-handle-support-requests-from-the-customer-center}

The RevenueCat SDK's Customer Center can let customers write to you from inside your app. FullRevenue stores each request, emails it to your support address and lists it under **Lifecycle > Support > Tickets**. Your help desk can also show the customer's subscription next to the conversation.

## Turn on tickets<a class="h-anchor" href="#turn-on-tickets" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#turn-on-tickets}
Open **Lifecycle > Support > Customer Center**.

1. Enter the **support email**. Tickets are sent there, with Reply-To set to the customer's address, so you answer from your inbox.
2. Turn on **Let customers create tickets** and choose who may (customers with an active subscription, without one, or everyone).
3. Choose which details the email includes: app user ID, active entitlements, total spent, customer since, last opened, app version, country, device and more.

The SDK reads these settings with the rest of the Customer Center configuration. A customer can send up to 5 tickets an hour, one device (IP address) up to 20, and the whole project receives up to 100 an hour, so a leaked SDK key cannot flood your inbox. The customer's email must be one plain address, and the message is cut at 5,000 characters. If tickets are off, the SDK offers its email link instead.

## Show subscription data in Intercom or Zendesk<a class="h-anchor" href="#show-subscription-data-in-intercom-or-zendesk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#show-subscription-data-in-intercom-or-zendesk}
FullRevenue has a ready app for each help desk. Both show the customer's status, active entitlements, plan, store, renewal or expiry date, billing issue, total spent, customer since, refund requests and open tickets, with a link to the customer in the dashboard.

## Intercom<a class="h-anchor" href="#intercom" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#intercom}
The Intercom inbox app is a [Canvas Kit](https://developers.intercom.com/docs/canvas-kit) app that you create in your own Intercom workspace. Intercom calls FullRevenue directly, and FullRevenue checks every request's signature, so no API key is involved.

1. In the [Intercom Developer Hub](https://app.intercom.com/a/apps/_/developer-hub), create an app and open **Canvas Kit**. For the **Inbox**, set the initialize URL to:
   - FullRevenue Cloud: `https://up.vocostar.com/v1/support/intercom/{project_id}/canvas`
   - Self-hosted: `<your server>/v1/support/intercom/{project_id}/canvas`

   Use your project ID, for example `https://up.vocostar.com/v1/support/intercom/proj1a2b3c4d/canvas`. The **Integrations → Intercom inbox** page in FullRevenue shows the exact URL to copy.
2. In the Developer Hub, open **Basic information** and copy the app's **client secret**. In FullRevenue, open **Integrations → Intercom inbox**, paste it as **Intercom app client secret** and click **Connect Intercom inbox**.
3. Install the app in your workspace and add it to the inbox sidebar.

**How a request is checked:** Intercom signs the raw request body with the client secret and sends the hex HMAC-SHA256 in `X-Body-Signature`. FullRevenue computes the same signature with the saved secret and answers 401 when it is missing or does not match. A project without a connected Intercom inbox answers 404.

**How the customer is found:** by the contact's user ID (`external_id`), which should be your app user ID, then by the contact's email against the customers' `$email` attribute. Without a match the sidebar says so. The answer is Canvas Kit components: a table of the fields above and an **Open in FullRevenue** button.

To send subscription events to Intercom contacts as well, use the separate [Intercom integration](/docs/guides/integrations#intercom).

## Zendesk<a class="h-anchor" href="#zendesk" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#zendesk}
The Zendesk app is a private ticket sidebar app. Its source is in the FullRevenue repository: [integrations/zendesk-app](https://github.com/fullappio/fullrevenue/tree/main/integrations/zendesk-app) (manifest, sidebar page, translations and logos). It looks the ticket requester up by email with `GET /v2/projects/{project_id}/support_summaries?email=`.

1. In FullRevenue, open **API keys** and create a secret key with only the `customer_information:customers:read` permission.
2. Download the [integrations/zendesk-app](https://github.com/fullappio/fullrevenue/tree/main/integrations/zendesk-app) folder, zip its contents (or run `zcli apps:package` in it) and upload the zip as a private app in Zendesk: **Admin Center › Apps and integrations › Zendesk Support apps › Upload private app** ([Zendesk's guide](https://developer.zendesk.com/documentation/apps/getting-started/uploading-and-installing-a-private-app/)). `zcli apps:create` in the folder does both.
3. Fill in the app's three settings:
   - **FullRevenue API URL:** `https://up.vocostar.com` on FullRevenue Cloud, or your server's URL.
   - **Project ID:** from **Project settings** in the dashboard, or the **Integrations → Zendesk** page.
   - **Secret API key:** the key from step 1. Zendesk keeps it as a secure setting and adds it to the request on Zendesk's servers, so agents' browsers never see it.
4. In FullRevenue, open **Integrations → Zendesk** and click **Mark as installed**, so the card shows the app as active.

**Self-hosted servers:** Zendesk sends a secure setting only to the domains listed in the manifest's `domainWhitelist` ([Zendesk's guide](https://developer.zendesk.com/documentation/apps/app-developer-guide/making-api-requests-from-a-zendesk-app/)). Add your server's host name to `domainWhitelist` in `manifest.json` (it lists `up.vocostar.com`) before you upload the app, for example `"domainWhitelist": ["fullrevenue.example.com"]`.

## Use the support summary from your own app<a class="h-anchor" href="#use-the-support-summary-from-your-own-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-the-support-summary-from-your-own-app}
Any other help desk can call the support summary with a secret API key that has `customer_information:customers:read`:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://up.vocostar.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/support_summaries?email=wren@example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">FULLREVENUE_SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

or, when you know the app user ID, `GET /v2/projects/{project_id}/customers/{app_user_id}/support_summary`. The answer has the customer's status, active entitlements, each subscription with its store, auto-renew state and expiry, total spent, refund requests, open tickets and a link to the customer in the dashboard ([API reference](/docs/api/extensions#support)). Call it from your app's backend, never from code that runs in an agent's browser, because the key is secret.
