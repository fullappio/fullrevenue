+++
title = "Custom domains | FullRevenue Docs"
description = "app/pay on Cloud and your server's /pay (or FULLREVENUE_PAY_URL) when self-hosted."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "custom-domains"
path = "/docs/guides/custom-domains"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Where do my purchase links and funnels live, and can I use my own domain? {#where-do-my-purchase-links-and-funnels-live-and-can-i-use-my-own-domain}

By default, every [purchase link](/docs/guides/purchase-links), [funnel](/docs/guides/funnels) and [redemption link](/docs/guides/redemption-links) lives on FullRevenue's address: `<pay base>/<project slug>/<page slug>`. You can move them to a domain you own, such as `pay.yourapp.com`: add two DNS records, click **Verify**, and the pages answer at `https://pay.yourapp.com/<page slug>`. On FullRevenue Cloud there is one more step, done by the FullRevenue team by hand for now: adding the domain's TLS certificate.

Both settings are in **Project settings → Domains**.

## The default address<a class="h-anchor" href="#the-default-address" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-default-address}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Where FullRevenue runs</th>
<th>Pay base</th>
<th>Example page</th>
</tr>
</thead>
<tbody>
<tr>
<td>FullRevenue Cloud</td>
<td><code>https://up.vocostar.com/pay</code></td>
<td><code>https://up.vocostar.com/pay/scanner/spring-sale</code></td>
</tr>
<tr>
<td>Self-hosted</td>
<td><code>https://&lt;your server&gt;/pay</code></td>
<td><code>https://fullrevenue.example.com/pay/scanner/spring-sale</code></td>
</tr>
<tr>
<td>Self-hosted with <code>FULLREVENUE_PAY_URL</code></td>
<td>The value you set</td>
<td><code>https://pay.example.com/scanner/spring-sale</code></td>
</tr>
</tbody>
</table></div>

- **Project slug.** Each project gets one from its name, such as `scanner`. Change it under **Project address**; it must be unique on the server. Every link and funnel follows at once, and the old address stops working.
- **Redemption links** live at `<pay base>/r/<token>`, outside any project.
- **`FULLREVENUE_PAY_URL`** (self-hosted) moves every project's pages. With a path, such as `https://api.example.com/pay`, pages live under it. Without a path, such as `https://pay.example.com`, the server answers that host at its root: point the host at the same server.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/web_domain</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> PUT</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/web_domain</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"slug":"scanner"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

## Use your own domain<a class="h-anchor" href="#use-your-own-domain" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-your-own-domain}
Use a subdomain you own, such as `pay.yourapp.com`. A CNAME cannot sit on a bare domain such as `yourapp.com` at most DNS providers.

1. In **Project settings → Domains**, enter the domain and click **Save domain**. Or with the API:

   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> PUT</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/web_domain</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"custom_domain":"pay.yourapp.com"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">web_domain</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">slug</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">scanner</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">custom_domain</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pay.yourapp.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">status</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pending</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">dns</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">CNAME</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">pay.yourapp.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">value</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">up.vocostar.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">},{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">TXT</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">name</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">_fullrevenue.pay.yourapp.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">value</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">fullrevenue-verify=k3m9q2x7z1c4v8b6n0p5w2e7</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}],</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>

2. Add the two records at your DNS provider, with the values from `dns`:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Type</th>
<th>Name</th>
<th>Value</th>
<th>Why</th>
</tr>
</thead>
<tbody>
<tr>
<td>CNAME</td>
<td><code>pay.yourapp.com</code></td>
<td>the CNAME target shown (on Cloud today, <code>up.vocostar.com</code>)</td>
<td>Sends the traffic to FullRevenue</td>
</tr>
<tr>
<td>TXT</td>
<td><code>_fullrevenue.pay.yourapp.com</code></td>
<td><code>fullrevenue-verify=&lt;token&gt;</code></td>
<td>Proves you own the domain</td>
</tr>
</tbody>
</table></div>

   With Cloudflare DNS, set the CNAME to **DNS only** (grey cloud).

3. Click **Verify**, or:

   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/web_domain/actions/verify</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

   FullRevenue reads both records through Cloudflare's DNS-over-HTTPS resolver. When both match, `status` becomes `verified`. Otherwise it is `failed`, and `error` says which record is wrong and what DNS answered, such as "The TXT record _fullrevenue.pay.yourapp.com must be … and was not found". DNS changes can take a few minutes. You can check 6 times a minute.

Once verified, the project's pages answer at the root of your domain:
- Pages: `https://pay.yourapp.com/<page slug>`
- Redemption links: `https://pay.yourapp.com/r/<token>`
- The calls the pages make: `https://pay.yourapp.com/api/...`

The `url` of every link and funnel switches to the new domain. The default address keeps working too. Send `{"custom_domain":null}` to remove it.

The domain serves these pages and nothing else. The API, sign-in and OAuth answer 404 there, so no FullRevenue session or login page ever lives on a domain you control.

**One verified domain belongs to one project.** Another project can type the same domain, but only the project that adds its TXT record can verify it, and a claim that is not verified never blocks you. Once your domain is verified, no other project can verify it.

## On FullRevenue Cloud: TLS is added by hand for now<a class="h-anchor" href="#on-fullrevenue-cloud-tls-is-added-by-hand-for-now" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#on-fullrevenue-cloud-tls-is-added-by-hand-for-now}
Browsers need a TLS certificate for `pay.yourapp.com`. FullRevenue Cloud serves custom domains through Cloudflare for SaaS, and **adding a verified domain there is a manual step for now**. After your domain shows as verified, the FullRevenue team adds it and Cloudflare issues the certificate once the CNAME resolves. Until then, `https://pay.yourapp.com` does not load: keep sharing the default address. The dashboard shows this note next to the domain.

The CNAME target on Cloud may change when this step is automated. Always use the value the dashboard shows.

## Self-hosted servers<a class="h-anchor" href="#self-hosted-servers" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#self-hosted-servers}
Your server answers a verified domain itself. You need:
- **DNS** pointing the domain at your server. By default the CNAME target is the pay host (the host of `FULLREVENUE_PAY_URL`, else your server's host). Set `FULLREVENUE_CUSTOM_DOMAIN_TARGET` to tell customers a different host, for example a load balancer's name.
- **TLS** for the domain at your reverse proxy, for example with Caddy's on-demand TLS or a certificate from Let's Encrypt.
- **The request's host** passed through to FullRevenue: the `Host` header, or `X-Forwarded-Host`. FullRevenue picks the project by host.

The default `docker-compose.yml` passes `FULLREVENUE_PAY_URL` and `FULLREVENUE_CUSTOM_DOMAIN_TARGET` from your `.env` to the container. See [Self-hosting](/docs/guides/self-hosting).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Sell on the web with Stripe](/docs/guides/web-billing)
- [Purchase links](/docs/guides/purchase-links), [Funnels](/docs/guides/funnels), [Redemption links](/docs/guides/redemption-links)
- [Extensions: Web billing](/docs/api/extensions#web-billing)
