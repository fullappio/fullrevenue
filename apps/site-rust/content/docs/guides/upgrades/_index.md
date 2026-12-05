+++
title = "How do I upgrade a self-hosted FullRevenue? | FullRevenue Docs"
description = "Back up the database, pull the new image and restart. The server applies new database migrations by itself when it starts; there is no separate migrate step."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "upgrades"
path = "/docs/guides/upgrades"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I upgrade a self-hosted FullRevenue? {#how-do-i-upgrade-a-self-hosted-fullrevenue}

Back up, pull, restart. The server applies any new database migrations when it starts, before it accepts requests, so there is no separate migration command. Your `.env` stays as it is.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">cd</span><span style="color:var(--code-string)"> fullrevenue</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> exec</span><span style="color:var(--code-constant)"> -T</span><span style="color:var(--code-string)"> db</span><span style="color:var(--code-string)"> pg_dump</span><span style="color:var(--code-constant)"> -U</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> -Fc</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-punct)"> ></span><span style="color:var(--code-string)"> fullrevenue-before-upgrade.dump</span><span style="color:var(--code-comment);font-style:italic">   # 1. back up</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> pull</span><span style="color:var(--code-comment);font-style:italic">                                                                             # 2. the new image</span></span>&#10;<span class="line"><span style="color:var(--code-function)">docker</span><span style="color:var(--code-string)"> compose</span><span style="color:var(--code-string)"> up</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-comment);font-style:italic">                                                                            # 3. restart</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> http://localhost:8787/v1/health</span><span style="color:var(--code-comment);font-style:italic">                                                         # 4. {"status":"ok"}</span></span></code></pre></div>

## What happens during the restart<a class="h-anchor" href="#what-happens-during-the-restart" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-happens-during-the-restart}
- The old container stops and the new one starts. Requests in between fail for a few seconds.
- **The SDKs handle this.** A failed receipt post is kept on the device and retried, and customer info comes from the SDK's cache.
- **Stores retry.** Apple and Google resend notifications that got no 2xx answer.
- **Webhooks wait.** Pending deliveries stay in the database and go out after the restart.

For no downtime at all, run two or more replicas behind a load balancer and replace them one at a time: see [High availability](/docs/guides/high-availability#upgrades-without-downtime). Read the release notes first; they list any breaking change and the steps it needs.

## If the new version does not start<a class="h-anchor" href="#if-the-new-version-does-not-start" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#if-the-new-version-does-not-start}
1. Read the log: `docker compose logs fullrevenue --tail 100`. A failed migration names the statement.
2. Go back to the build that worked: set `FULLREVENUE_IMAGE=ghcr.io/fullappio/fullrevenue:<date or commit tag>` in `.env` and run `docker compose up -d`. The tags are listed on the [package page](https://github.com/fullappio/fullrevenue/pkgs/container/fullrevenue).
3. If a migration already ran, restore the backup as described in [Backups](/docs/guides/backups#restore), then start the previous version.

## Keep up with changes<a class="h-anchor" href="#keep-up-with-changes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#keep-up-with-changes}
- Watch the [server repository](https://github.com/fullappio/fullrevenue) for commits and, later, releases.
- The image is built from `main` on every change (tagged `latest`, by date and by commit) and on every release tag. Pin a date or commit tag in `.env` to choose when you upgrade.
- Migrations live in `packages/db/migrations`. Each upgrade applies the ones your database has not seen, in order.
- Accounts made by builds from before 2026-09-30 used 210,000 password-hashing iterations; newer builds use 100,000. Both verify on a self-hosted server, so nobody needs to reset a password.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Backups](/docs/guides/backups)
- [High availability](/docs/guides/high-availability)
- [Self-hosting](/docs/guides/self-hosting)
- [Going to production](/docs/guides/going-to-production)
