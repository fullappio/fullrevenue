+++
title = "How do I back up and restore a self-hosted FullRevenue? | FullRevenue"
description = "Everything lives in Postgres. Back it up with pg_dump on a schedule, keep copies off the server, and restore with pg_restore while the FullRevenue container is stopped."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "backups"
path = "/docs/guides/backups"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I back up and restore a self-hosted FullRevenue? {#how-do-i-back-up-and-restore-a-self-hosted-fullrevenue}

All of FullRevenue's state is in Postgres: projects, apps and their store credentials, the catalog, customers, purchases, events, webhook deliveries and API key hashes. Back up the database with `pg_dump` on a schedule and keep the copies somewhere other than the server. The container itself holds nothing you need to keep.

## Back up<a class="h-anchor" href="#back-up" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#back-up}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># A compressed custom-format dump of the bundled Postgres</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> exec</span><span style="color:var(--code-constant)"> -T</span><span style="color:var(--code-string)"> db</span><span style="color:var(--code-string)"> pg_dump</span><span style="color:var(--code-constant)"> -U</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> -Fc</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-punct)"> ></span><span style="color:var(--code-string)"> fullrevenue-</span><span style="color:var(--code-punct)">$(</span><span style="color:var(--code-function)">date</span><span style="color:var(--code-string)"> +%F</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-string)">.dump</span></span></code></pre></div>

Run it daily, for example from cron, and copy the file to object storage:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Cron</span><button type="button" class="copy" aria-label="Copy Cron code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="cron"><code><span class="line"><span>15 3 * * * cd /srv/fullrevenue &#x26;&#x26; docker compose exec -T db pg_dump -U fullrevenue -Fc fullrevenue > /backups/fullrevenue-$(date +\%F).dump</span></span></code></pre></div>

- **The dump contains secrets.** App store credentials (the App Store `.p8` key, Google service account JSON) and webhook signing secrets are stored in the database. Encrypt backups and limit who can read them.
- **Managed Postgres** (RDS, Cloud SQL, Neon, Supabase and others) has its own point-in-time recovery. Turn it on; it covers you between dumps.
- **Store the signing key separately.** `FULLREVENUE_SIGNING_KEY` is not in the database. Keep it in your password manager.

## Restore<a class="h-anchor" href="#restore" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#restore}
Stop the API, restore, start it again:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> stop</span><span style="color:var(--code-string)"> fullrevenue</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> exec</span><span style="color:var(--code-constant)"> -T</span><span style="color:var(--code-string)"> db</span><span style="color:var(--code-string)"> pg_restore</span><span style="color:var(--code-constant)"> -U</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> --clean</span><span style="color:var(--code-constant)"> --if-exists</span><span style="color:var(--code-punct)"> &#x3C;</span><span style="color:var(--code-string)"> fullrevenue-2026-09-30.dump</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> start</span><span style="color:var(--code-string)"> fullrevenue</span></span></code></pre></div>

After a restore, the database is as it was at the dump. Purchases made since then come back by themselves:
- Apps post receipts again on their next `syncPurchases()`, restore or purchase.
- Store notifications that failed while the server was down are retried by Apple and Google.
- For a long gap, re-run the migration importer from RevenueCat if you are still in a [dual run](/docs/migrate/dual-run), or ask users to restore purchases.

## Start over<a class="h-anchor" href="#start-over" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#start-over}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> down</span><span style="color:var(--code-constant)"> -v</span><span style="color:var(--code-comment);font-style:italic">   # deletes the volume: every customer and purchase</span></span></code></pre></div>

## Export one project<a class="h-anchor" href="#export-one-project" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#export-one-project}
`pg_dump` copies the whole server. To keep or load a single project, download its full export (**Project settings → Export and move → Export project**, or `fullrevenue-cli export`): every table as JSON Lines with a manifest and checksums, loadable into any FullRevenue server. See [Move projects and export everything](/docs/guides/move-projects).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Move projects and export everything](/docs/guides/move-projects)
- [Upgrades](/docs/guides/upgrades)
- [Self-hosting](/docs/guides/self-hosting)
- [Going to production](/docs/guides/going-to-production)
