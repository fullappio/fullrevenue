+++
title = "What do I do if I forgot my FullRevenue password? | FullRevenue Docs"
description = "Click Forgot password? on the sign-in page and follow the emailed link within 1 hour."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "forgot-password"
path = "/docs/help/forgot-password"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# What do I do if I forgot my FullRevenue password? {#what-do-i-do-if-i-forgot-my-fullrevenue-password}

Click **Forgot password?** on the sign-in page, enter your email address and open the link FullRevenue emails you. The link works **once** and expires after **1 hour**. Choose a new password (at least 8 characters) and you are signed in. Setting it **signs you out on every other device** and makes older reset links stop working.

## What to expect<a class="h-anchor" href="#what-to-expect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-to-expect}
- **The page always says the same thing:** "If an account uses this email, we sent it a link". It says this whether or not an account exists, so nobody can use the form to find out who has an account.
- **The email comes from FullRevenue.** On FullRevenue Cloud the sender is `no-reply@vocostar.com`. Check your spam folder if it does not arrive within a few minutes.
- **Limits:** 5 requests per network address per 15 minutes, then the page asks you to wait. At most 3 reset emails per address per hour; more requests show the same message but send nothing.
- **An expired or used link** shows a message on the reset page. Ask for a new one.

## On a self-hosted server<a class="h-anchor" href="#on-a-self-hosted-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#on-a-self-hosted-server}
A self-hosted server sends email only when its admin set `FULLREVENUE_SMTP_URL`. Without it:

1. **The link is in the server log.** Request the reset, then run `docker compose logs fullrevenue` and copy the link from the email printed there. See [Email](/docs/guides/self-hosting#email).
2. **Or reset the password from the command line**, straight against the database: `fullrevenue-cli admin reset-password <email>`. See [Reset a password without email](/docs/guides/self-hosting#reset-a-password-without-email).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Invite your team](/docs/guides/team)
- [Self-hosting](/docs/guides/self-hosting)
- [Password reset endpoints](/docs/api/extensions#email-a-password-reset-link)
