+++
title = "Why are webhooks not arriving? | FullRevenue Docs"
description = "Check the webhook's delivery log first. Most misses are a filter that excludes the event, a backend that answers something other than 200, or a URL the server cannot\u2026"
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "webhooks-not-arriving"
path = "/docs/help/webhooks-not-arriving"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Why are webhooks not arriving? {#why-are-webhooks-not-arriving}

Open the webhook's delivery log first: it shows every attempt with its HTTP status and error. No delivery at all means a filter excluded the event, or the webhook did not exist yet when the event happened. Deliveries marked `pending` or `failed` mean your backend answered something other than **HTTP 200**, timed out after 60 seconds, or could not be reached.

## Look at the deliveries<a class="h-anchor" href="#look-at-the-deliveries" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#look-at-the-deliveries}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-string)">https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/webhooks/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">WEBHOOK_ID/deliveries?status=failed</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

The dashboard's **Webhooks** page shows the same log. For a project-wide view, `GET /v2/projects/{project_id}/setup_health` has a `webhooks` block with the delivered share over the last 24 hours and every webhook whose last attempt failed.

To check the wiring end to end, send a `TEST` event:
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-string)">  https://fullrevenue.example.com/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">PROJECT_ID</span><span style="color:var(--code-string)">/integrations/webhooks/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-fg)">WEBHOOK_ID</span><span style="color:var(--code-string)">/test</span></span></code></pre></div>

## No delivery at all<a class="h-anchor" href="#no-delivery-at-all" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#no-delivery-at-all}
1. **The environment filter excludes it.** A webhook with `environment: "production"` never receives sandbox or Test Store events. Test Store purchases are always sandbox. Set `environment` to `null` for both.
2. **The event type filter excludes it.** If `event_types` is set, only those types are sent.
3. **The app filter excludes it.** If `app_id` is set, events from other apps are skipped.
4. **The webhook did not exist yet.** Deliveries are queued when the event happens, for the webhooks that exist then. A webhook you add later does not get older events.
5. **No event happened.** An imported customer produces no events unless the import ran with `--emit-events`. A purchase FullRevenue has not seen, reported only by a store notification, produces nothing unless `track_new_purchases` is on. See [Why are store notifications not arriving?](/docs/help/store-notifications-not-arriving)
6. **The event type is never sent, or only on request.** FullRevenue accepts `TEMPORARY_ENTITLEMENT_GRANT` and `INVOICE_ISSUANCE` in filters but never produces them, and sends `SUBSCRIBER_ALIAS` and the funnel types (`FUNNEL_VIEWED`, `FUNNEL_STEP_COMPLETED`, `FUNNEL_PURCHASE`) only to webhooks whose filter names them. See [Webhooks](/docs/guides/webhooks).

## Deliveries that fail<a class="h-anchor" href="#deliveries-that-fail" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#deliveries-that-fail}
1. **Your backend answers something other than 200.** Only 200 counts as delivered. A 201, 204 or redirect is a failure and is retried. Answer 200 as soon as you have stored the event, and do slow work afterwards.
2. **Your backend is too slow.** FullRevenue waits 60 seconds, then counts the attempt as failed.
3. **Signature checks reject the request.** Verify `X-RevenueCat-Webhook-Signature` against the raw request body, not re-serialized JSON, with the `whsec_` secret of this webhook. The header is `t=<unix seconds>,v1=<hex HMAC-SHA256 of "<t>.<body>">`. A new signature is made for every attempt. See [Webhooks](/docs/guides/webhooks) for verification code.
4. **The `Authorization` header does not match.** If you set `authorization_header` on the webhook, FullRevenue sends it exactly as stored. Compare it with what your backend expects.
5. **The server cannot reach the URL.** A self-hosted container cannot reach `localhost` on your computer. Use `http://host.docker.internal:<port>` on Mac and Windows, and on Linux add `extra_hosts: ["host.docker.internal:host-gateway"]` to the service.

## Retries and timing<a class="h-anchor" href="#retries-and-timing" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#retries-and-timing}
- The server sends due webhooks from a background job every 30 seconds, and right after a purchase.
- A failed attempt is retried after 5, 10, 20, 40 and 80 minutes. After that the delivery is marked `failed`. This matches RevenueCat's schedule ([RevenueCat docs](https://www.revenuecat.com/docs/integrations/webhooks)).
- Retry by hand from the dashboard, or with `POST /v2/projects/{project_id}/webhooks/{webhook_id}/deliveries/{delivery_id}/retry`.
- Delivery is at least once. Deduplicate on `event.id`.

A real delivery, captured from a local run, looks like this:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>POST /api/webhooks/fullrevenue</span></span>&#10;<span class="line"><span>content-type: application/json</span></span>&#10;<span class="line"><span>user-agent: FullRevenue-Webhooks/1.0</span></span>&#10;<span class="line"><span>x-revenuecat-webhook-signature: t=1790800914,v1=5e6c0809f9b7b24f7ae36f4744b3b04868222411db4b24c60e6e390c5e9c495f</span></span>&#10;<span class="line"><span></span></span>&#10;<span class="line"><span>{"event":{"id":"E6BD2240-52BB-444A-8C96-AA85468119C6","type":"INITIAL_PURCHASE","store":"PROMOTIONAL","app_user_id":"user_9","environment":"PRODUCTION","product_id":"rc_promo_pro_weekly","period_type":"PROMOTIONAL", "...": "..."},"api_version":"1.0"}</span></span></code></pre></div>

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Webhooks](/docs/guides/webhooks)
- [Webhook events](/docs/api/webhook-events)
- [Troubleshooting by symptom](/docs/help/troubleshooting)
