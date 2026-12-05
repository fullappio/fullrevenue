+++
title = "Self-hosting an in-app purchase backend: when, cost, how to run"
description = "Self-host an in-app purchase server with Docker Compose and Postgres. See when it makes sense, what a small VPS costs, data residency, backups and upgrades."
template = "blog-post.html"
sort_by = "none"

[extra]
slug = "self-hosted-in-app-purchase-server"
path = "/blog/self-hosted-in-app-purchase-server"
active_nav = "/blog"
og_type = "article"
image = "og/blog/self-hosted-in-app-purchase-server.png"
image_width = 1200
image_height = 630
image_alt = "Self-hosting an in-app purchase backend: when, cost, how to run"
modified = "2026-11-23"
+++


# Self-hosting an in-app purchase backend: when, cost, how to run {#self-hosting-an-in-app-purchase-backend-when-cost-how-to-run}

Most apps should start on [FullRevenue Cloud](https://up.vocostar.com/signup), where Pro costs $0 until your apps make $10,000 a month and there is no server to run. This post is for teams that must run their own.

Self-hosting an in-app purchase backend makes sense when you must keep purchase data in a region you choose, when you want no revenue share at scale, or when your company requires software it can read and run itself. With FullRevenue it is one Docker image next to Postgres 16, served on one port. A small app fits on a $12 server, plus $15 for managed Postgres if you want one. The real cost is your time: you own uptime, backups and upgrades.

![Architecture: an HTTPS proxy in front of the FullRevenue container, which stores data in Postgres 16 on a persistent volume](/blog/assets/self-hosted-in-app-purchase-server/cover.svg)

## The short answer<a class="h-anchor" href="#the-short-answer" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-short-answer}

- **Run it:** `git clone`, copy `.env.example` to `.env`, set `POSTGRES_PASSWORD`, run `docker compose up -d`.
- **What runs:** one `fullrevenue` container (SDK API, REST API, store notifications and the dashboard) and one Postgres 16 container with a persistent volume.
- **Cost:** the software is free (AGPL-3.0). Servers start at about $12 a month at list prices.
- **Choose it for:** data residency, no revenue share, running inside your own cloud, or code you can read.
- **Skip it if:** you want no operations work. FullRevenue Cloud Pro costs $0 until your apps make $10,000 a month.

## When self-hosting makes sense<a class="h-anchor" href="#when-self-hosting-makes-sense" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#when-self-hosting-makes-sense}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Reason</th>
<th>Why self-hosting fits</th>
<th>Alternative</th>
</tr>
</thead>
<tbody>
<tr>
<td>Data residency</td>
<td>Purchases, customers and receipts live in your own Postgres, in the region you pick</td>
<td>Cloud, if its region and terms are enough for you</td>
</tr>
<tr>
<td>Cost at scale</td>
<td>No revenue share and no limit on tracked revenue. RevenueCat's 1% of tracked revenue is <a href="https://www.revenuecat.com/docs/welcome/set-up-revenuecat/account-management">$500 a month at $50,000</a></td>
<td>FullRevenue Cloud Pro, 0.5% above $10,000, never more than $999 a month</td>
</tr>
<tr>
<td>Regulated apps</td>
<td>You control who can read data and how long it is kept</td>
<td>Ask your compliance team what a hosted vendor must show</td>
</tr>
<tr>
<td>Agencies with many apps</td>
<td>One server holds many projects and apps</td>
<td>Cloud projects</td>
</tr>
<tr>
<td>Reading and changing the code</td>
<td>The server decides who gets paid access. You can read it, test it and patch it</td>
<td>Not possible with a closed service</td>
</tr>
<tr>
<td>An internal network</td>
<td>The server can sit behind your own firewall, reachable by Apple and Google over HTTPS only</td>
<td>Not possible on a hosted service</td>
</tr>
</tbody>
</table></div>

It does not make sense when you are small, do not want to be on call, and a hosted service costs you nothing at your size. See [RevenueCat pricing in 2026](https://up.vocostar.com/blog/revenuecat-pricing-explained) for the break-even sums.

### Data residency in plain terms<a class="h-anchor" href="#data-residency-in-plain-terms" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#data-residency-in-plain-terms}

If your customers are in the EU, you may need to keep personal data in the EU or rely on a legal transfer mechanism. The European Commission's [page on international data protection](https://commission.europa.eu/law/law-topic/data-protection/international-dimension-data-protection_en) lists adequacy decisions and standard contractual clauses as the two main routes for transfers outside the EU and EEA. Self-hosting is the simplest way to keep the database in a region of your choice, for example Frankfurt or Amsterdam. DigitalOcean's [regional availability page](https://docs.digitalocean.com/platform/regional-availability/) lists Frankfurt (FRA1) and Amsterdam (AMS3), among other regions, for both servers and managed databases. Other clouds offer EU regions too. Remember that the stores themselves (Apple, Google) still process purchases under their own terms. This is not legal advice.

## What it costs<a class="h-anchor" href="#what-it-costs" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-it-costs}

These are list prices checked on October 1, 2026. They change, so check before you plan.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Option</th>
<th>Price</th>
<th>What you get</th>
</tr>
</thead>
<tbody>
<tr>
<td>DigitalOcean Droplet, <a href="https://www.digitalocean.com/pricing/droplets">Basic</a></td>
<td>$12 a month</td>
<td>2 GiB RAM, 1 vCPU, 50 GiB SSD, 2,000 GiB transfer</td>
</tr>
<tr>
<td>DigitalOcean Droplet, larger</td>
<td>$24 a month</td>
<td>2 GiB RAM, 2 vCPU, 60 GiB SSD, 3,000 GiB transfer</td>
</tr>
<tr>
<td>DigitalOcean <a href="https://www.digitalocean.com/pricing/managed-databases">managed PostgreSQL</a></td>
<td>$15.15 a month and up</td>
<td>1 GiB RAM, 1 vCPU, 10 to 30 GiB storage</td>
</tr>
<tr>
<td><a href="https://railway.com/pricing">Railway</a> Hobby</td>
<td>$5 a month with $5 of included usage</td>
<td>Memory at $10 per GB a month and CPU at $20 per vCPU a month beyond that</td>
</tr>
<tr>
<td>Your own hardware or cloud account</td>
<td>Your cost</td>
<td>Everything</td>
</tr>
</tbody>
</table></div>

![Bar chart of monthly cost at 50,000 dollars of tracked revenue: RevenueCat 500 dollars, FullRevenue Cloud 200 dollars, self-host with managed Postgres about 27 dollars, self-host on one server 12 dollars](/blog/assets/self-hosted-in-app-purchase-server/cost-bars.svg)

A sensible starting setup is a $12 Droplet that runs the Compose file, which includes Postgres, or the same Droplet plus the $15.15 managed database. That is $12 to about $27 a month. At $50,000 of monthly tracked revenue, RevenueCat bills $500, so the saving is over $470 a month, or about $5,700 a year. We have not load-tested FullRevenue at your scale. A large app should size the server and the database by watching real use, and may need a bigger plan.

Add the costs that are not on a price list:

- **Backups.** Object storage for daily dumps is cheap, and a managed database has point-in-time recovery.
- **Email.** Password resets, team invites and alerts need an SMTP provider. Many have free tiers.
- **Domain and TLS.** A domain, and a proxy such as Caddy that renews certificates itself.
- **Monitoring.** An uptime check on `GET /v1/health`.
- **Your time.** The first start takes a few minutes, mostly the image build. HTTPS, email and backups take longer. After that you watch alerts and run upgrades, until something breaks.

The break-even against RevenueCat's published rule, 1% of all tracked revenue once above $2,500, is a $27 server at about $2,700 of monthly revenue. Below $10,000 a month, FullRevenue Cloud Pro costs $0, so self-hosting there is about control, not cost.

## How to run it<a class="h-anchor" href="#how-to-run-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-to-run-it}

You need Docker, Docker Compose, a server with a public IP and a domain name. The [self-hosting guide](https://up.vocostar.com/docs/guides/self-hosting) has every setting.

### Step 1: Start it<a class="h-anchor" href="#step-1-start-it" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-1-start-it}

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">git</span><span style="color:var(--code-string)"> clone</span><span style="color:var(--code-string)"> https://github.com/fullappio/fullrevenue.git</span></span>&#10;<span class="line"><span style="color:var(--code-function)">cd</span><span style="color:var(--code-string)"> fullrevenue</span></span>&#10;<span class="line"><span style="color:var(--code-function)">cp</span><span style="color:var(--code-string)"> .env.example</span><span style="color:var(--code-string)"> .env</span><span style="color:var(--code-comment);font-style:italic">          # set POSTGRES_PASSWORD before the first start</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> up</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-comment);font-style:italic">          # pulls ghcr.io/fullappio/fullrevenue and starts FullRevenue and Postgres</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-string)"> http://localhost:8787/v1/health</span><span style="color:var(--code-comment);font-style:italic">        # {"status":"ok"}</span></span></code></pre></div>

Compose pulls the published image, `ghcr.io/fullappio/fullrevenue` (amd64 and arm64). The server applies database migrations itself when it starts.

Open `http://localhost:8787/login` and sign up. **The first account is the owner.** After that, sign-up closes to everyone except the people you invite, unless you set `FULLREVENUE_ALLOW_SIGNUP=true`.

**Expected output:** `{"status":"ok"}` from the health check, and the dashboard at `/login`.

### Step 2: Put HTTPS in front<a class="h-anchor" href="#step-2-put-https-in-front" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-2-put-https-in-front}

Apple and Google send store notifications only to public HTTPS URLs, and apps should never talk to your server over plain HTTP. Caddy gets and renews certificates by itself:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span># Caddyfile</span></span>&#10;<span class="line"><span>fullrevenue.example.com {</span></span>&#10;<span class="line"><span>  reverse_proxy localhost:8787</span></span>&#10;<span class="line"><span>}</span></span></code></pre></div>

FullRevenue builds the notification URLs and the proxy URL it shows in the dashboard from `X-Forwarded-Host` and `X-Forwarded-Proto`. Check that the app page shows `https://fullrevenue.example.com/v1/notifications/...`.

### Step 3: Set the important variables<a class="h-anchor" href="#step-3-set-the-important-variables" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-3-set-the-important-variables}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>POSTGRES_PASSWORD</code></td>
<td>Password of the bundled Postgres. Set it before the first start, because it is written into the volume then</td>
</tr>
<tr>
<td><code>FULLREVENUE_PORT</code></td>
<td>Host port, default <code>8787</code></td>
</tr>
<tr>
<td><code>FULLREVENUE_ALLOW_SIGNUP</code></td>
<td>Default <code>false</code>. Only the owner can sign up, plus invitees</td>
</tr>
<tr>
<td><code>FULLREVENUE_SMTP_URL</code>, <code>FULLREVENUE_MAIL_FROM</code>, <code>FULLREVENUE_PUBLIC_URL</code></td>
<td>Outgoing email for resets, invites and alerts. Without SMTP, emails are printed to the server log</td>
</tr>
<tr>
<td><code>FULLREVENUE_SIGNING_KEY</code></td>
<td>Turns on response signing. Optional</td>
</tr>
<tr>
<td><code>DATABASE_URL</code></td>
<td>Use your own Postgres 16, for example a managed one, and remove the <code>db</code> service</td>
</tr>
</tbody>
</table></div>

Run one `fullrevenue` container per database. Its background job has no lock across processes, so two containers could send a webhook twice.

### Step 4: Connect your stores and your app<a class="h-anchor" href="#step-4-connect-your-stores-and-your-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-4-connect-your-stores-and-your-app}

Add each store app, its credentials and its notification URL, as in the [App Store guide](https://up.vocostar.com/docs/guides/app-store) and the [Google Play guide](https://up.vocostar.com/docs/guides/google-play). Then point the SDK at your server:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">string</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://fullrevenue.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)!</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span></span>&#10;<span class="line"><span style="color:var(--code-function)">    with</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Configuration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_YourKey</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">entitlementVerificationMode</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .disabled</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">        .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">)</span></span></code></pre></div>

Every SDK has the same setting. The [SDK guides](https://up.vocostar.com/docs/sdks) show each one. A self-hosted server signs responses with its own key, which neither the FullRevenue SDK nor RevenueCat's SDK trusts. So set entitlement verification to disabled, as above. The iOS and Android SDKs default to informational mode and need the setting.

### Step 5: Back up<a class="h-anchor" href="#step-5-back-up" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-5-back-up}

Everything is in Postgres, including store credentials, so encrypt backups. A daily dump:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> exec</span><span style="color:var(--code-constant)"> -T</span><span style="color:var(--code-string)"> db</span><span style="color:var(--code-string)"> pg_dump</span><span style="color:var(--code-constant)"> -U</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> -Fc</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-punct)"> ></span><span style="color:var(--code-string)"> fullrevenue-</span><span style="color:var(--code-punct)">$(</span><span style="color:var(--code-function)">date</span><span style="color:var(--code-string)"> +%F</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-string)">.dump</span></span></code></pre></div>

Copy the file off the server, and do one test restore before you need it. Keep `FULLREVENUE_SIGNING_KEY` in a password manager, because it is not in the database. See [Backups](https://up.vocostar.com/docs/guides/backups).

### Step 6: Upgrade<a class="h-anchor" href="#step-6-upgrade" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-6-upgrade}

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> exec</span><span style="color:var(--code-constant)"> -T</span><span style="color:var(--code-string)"> db</span><span style="color:var(--code-string)"> pg_dump</span><span style="color:var(--code-constant)"> -U</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> -Fc</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-punct)"> ></span><span style="color:var(--code-string)"> fullrevenue-before-upgrade.dump</span></span>&#10;<span class="line"><span style="color:var(--code-function)">git</span><span style="color:var(--code-string)"> pull</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> up</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-constant)"> --build</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> http://localhost:8787/v1/health</span></span></code></pre></div>

Requests fail for a few seconds during the restart. The SDKs keep the purchase on the device and retry, and customer info comes from the SDK's cache. Apple and Google resend notifications that got no 2xx answer. Pending webhooks wait in the database. See [Upgrades](https://up.vocostar.com/docs/guides/upgrades).

![FullRevenue dashboard overview with metrics and setup health](/blog/assets/self-hosted-in-app-purchase-server/dashboard.png)

## What happens when your server is down<a class="h-anchor" href="#what-happens-when-your-server-is-down" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-when-your-server-is-down}

This is the question every self-hoster asks. Short outages are survivable:

- **Paying customers keep access.** When the server answers 5xx or is unreachable, the SDKs compute entitlements on the device from the store's record of purchases, using a product-to-entitlement mapping they cached. See [offline entitlements](https://up.vocostar.com/docs/guides/offline-entitlements).
- **Apple retries.** For V2 notifications, five times, at 1, 12, 24, 48 and 72 hours after the previous attempt in production ([Apple](https://developer.apple.com/documentation/appstoreservernotifications/responding-to-app-store-server-notifications)). Apple's Get Notification History endpoint covers 180 days of missed messages.
- **Google retries** through Pub/Sub when your endpoint answers 500 or 503.
- **Purchases wait.** An app keeps an unposted purchase and tries again when your server returns.

Long outages are another matter. New customers cannot finish a purchase in your backend, and webhooks stop. Use uptime monitoring and a runbook. The [production checklist](https://up.vocostar.com/docs/guides/going-to-production) lists what to check before you go live.

## Honest limits<a class="h-anchor" href="#honest-limits" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#honest-limits}

- FullRevenue launched in 2026, so it has far less production history than RevenueCat. Run your own sandbox purchase before you depend on it.
- Run one server container per database for now.
- You carry security patches, backups and on-call duty.
- RevenueCat has years of production use and a [SOC 2 Type II](https://www.revenuecat.com/security-and-compliance) audit. If you need that paper today, check whether you can meet your own review another way.

## Do it with FullRevenue<a class="h-anchor" href="#do-it-with-fullrevenue" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#do-it-with-fullrevenue}

1. Try the same software on [FullRevenue Cloud](https://up.vocostar.com/signup) first. Pro costs $0 until your apps make $10,000 a month, and Cloud uses the same code and API as self-hosting, so you can move either way.
2. When you are ready, run the Compose file on a $12 server and point a domain at it.
3. Add HTTPS, SMTP and a daily backup.
4. Connect your stores and set the proxy URL in a test build.
5. Import from RevenueCat and run both systems side by side with the [migration guide](https://up.vocostar.com/blog/migrating-from-revenuecat-without-data-loss).

[Start for free on FullRevenue Cloud](https://up.vocostar.com/signup)

## FAQ<a class="h-anchor" href="#faq" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#faq}

### How much does it cost to self-host an in-app purchase server?<a class="h-anchor" href="#how-much-does-it-cost-to-self-host-an-in-app-purchase-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-much-does-it-cost-to-self-host-an-in-app-purchase-server}

The FullRevenue software is free. A small app runs on a $12-a-month server at DigitalOcean list prices, or about $27 with a managed Postgres database. Backups, email and your own time are extra.

### What do I need to run FullRevenue myself?<a class="h-anchor" href="#what-do-i-need-to-run-fullrevenue-myself" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-do-i-need-to-run-fullrevenue-myself}

Docker with Compose, a server with a public IP, a domain with HTTPS in front, and Postgres 16, which the Compose file includes. Apple and Google must be able to reach the notification URLs over HTTPS.

### Does self-hosting give me data residency?<a class="h-anchor" href="#does-self-hosting-give-me-data-residency" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#does-self-hosting-give-me-data-residency}

You choose where the server and the database run, so you can keep purchase data in a region such as Frankfurt. Apple and Google still process the purchases themselves. Ask a lawyer about your own obligations.

### Can I move between Cloud and self-hosted later?<a class="h-anchor" href="#can-i-move-between-cloud-and-self-hosted-later" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-move-between-cloud-and-self-hosted-later}

Yes. Cloud and self-host run the same code and the same API, so you can start on one and move to the other. Your SDK change is only the proxy URL.

### Can I run more than one server for high availability?<a class="h-anchor" href="#can-i-run-more-than-one-server-for-high-availability" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#can-i-run-more-than-one-server-for-high-availability}

Not yet. Run one FullRevenue container per database. The background job has no lock across processes, so two containers could send a webhook twice.

**About FullRevenue.** FullRevenue is an open-source (AGPL-3.0) backend for in-app purchases and subscriptions on the App Store, Google Play and the web. Start for free on [FullRevenue Cloud](https://up.vocostar.com/signup): Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. New apps install the [FullRevenue SDK](/docs/sdks) and pass their key. Apps that ship the RevenueCat SDK point its proxy URL at FullRevenue and keep their code, offerings and customers. Read the [quickstart](/docs/getting-started/quickstart) or the code on [GitHub](https://github.com/fullappio/fullrevenue).
