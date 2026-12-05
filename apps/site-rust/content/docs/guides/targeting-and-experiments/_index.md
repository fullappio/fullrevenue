+++
title = "Targeting and experiments | FullRevenue Docs"
description = "Show different offerings to different customers with audiences and targeting rules on the Targeting page (Live, Scheduled, Inactive), set the default offering, use\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "targeting-and-experiments"
path = "/docs/guides/targeting-and-experiments"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Targeting and experiments {#targeting-and-experiments}

Your app asks for the current offering, and with placements for the offering of one spot in the app. FullRevenue decides which offering that is for each customer, so you can change what each audience sees without an app release:

- **Targeting rules** give an audience its own offering, now or between two dates.
- **Experiments** split customers between two to four offerings and measure which earns more. They have their own guide: [Experiments](/docs/guides/experiments).
- **The default offering** is what everyone else sees.

## Audiences<a class="h-anchor" href="#audiences" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#audiences}

An audience is a set of conditions on customers. Conditions in a group must all be true; separate groups are alternatives. Fields include country, platform, app version, SDK version, locale, subscription status (`active`, `trialing`, `expired`, `never`), active entitlements, total spent, first and last seen dates, latest product, email, attribution (campaign, media source) and any custom attribute (`customAttribute:<key>`).

Create one under **Targeting > Audiences**. **Preview** shows how many of your customers match today. Targeting rules and experiments can use a saved audience; an experiment can also have conditions of its own. An audience holds up to 20 groups of up to 50 conditions each (a field name up to 200 characters, a value up to 5,000). An audience that a rule or any experiment uses, stopped experiments included, cannot be deleted (409).

## The Targeting page<a class="h-anchor" href="#the-targeting-page" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-targeting-page}

**Targeting** has four tabs:

- **Live** lists the rules that are on, whose start date has passed or is empty, and whose end date is ahead or empty.
- **Scheduled** lists the rules that are on with a start date ahead. They move to Live when it comes.
- **Inactive** lists the rules that are turned off, and the rules past their end date.
- **Audiences** lists the saved audiences.

Each rule is a card that reads as sentences: "If customer matches **Gold plan** then show `promo` for `onboarding_end`", one line per placement, and "`default` for all other cases" (or "for every placement" when it has no placements). "Any audience" means everyone. The card also shows the rule's name, its position, its schedule and a status tag: Live, Scheduled, Ended or Off.

The **…** menu on a card has:

- **Edit** opens the rule dialog.
- **Turn on** and **Turn off** move the rule between the tabs.
- **Move up** and **Move down** change its position. You can also drag the card's handle, or press the up and down arrow keys on it. Moving rules in one tab keeps the other tabs' rules in their places.
- **Duplicate** makes a copy that is turned off, in Inactive.
- **Delete** removes the rule. Customers it matched get the next matching rule, or the default offering.

### The default offering<a class="h-anchor" href="#the-default-offering" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-default-offering}

Below the live rules, **Select default offering** shows the offering customers get when no rule matches them and they are in no experiment. Picking another one asks for confirmation and makes it the project's current offering, the same setting as in Product catalog.

### Create a rule<a class="h-anchor" href="#create-a-rule" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#create-a-rule}

**New rule** has two choices:

1. **Create from scratch** opens the rule dialog:
   - **Name**.
   - **Audience**: a saved audience, or **Any audience** for everyone.
   - **Current offering**: what `Offerings.current` returns for them, and what every placement not listed shows.
   - **Placements** (optional): a placement id, such as `onboarding_end`, and its offering or **No paywall**. Placement ids are letters, digits, dots, dashes or underscores.
   - **Starts** and **Ends** (optional): an empty start means as soon as the rule is on; an empty end means until you turn it off. The end must be after the start.

   The dialog checks placement ids and dates and lists only offerings that are not archived. The API checks less: it accepts any placement id and any dates, and a rule may name an archived offering, which the SDK never receives (that customer gets the project's current offering, and the placement is left out).
2. **Create with FullRevenue AI** asks who should see which offering ("Show the promo offering to customers in Germany") and opens a new [FullRevenue AI](/docs/guides/fullrevenue-ai) conversation. The assistant prepares the `create-targeting-rule` call with the name, offering, saved audience, placements and dates. After you approve it, the rule is created **turned off**, in Inactive. Turn it on when it looks right.

New rules go to the end of the order and start off.

## How rules decide<a class="h-anchor" href="#how-rules-decide" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-rules-decide}

Rules are checked from the top. The first live rule whose audience matches decides the customer's current offering and placement offerings. Before rules, two things win:

1. **An offering override** for one customer, set through the API (`assign_offering`), wins over everything.
2. **An experiment** the customer is in, or one that enrolls them on this request, wins over targeting. A variant's placements are laid over the matching rule's placements. See [How customers join](/docs/guides/experiments#how-customers-join).

Customers no rule matches get the default offering. When a rule matched, the SDK's offerings response carries `targeting: { revision, rule_id }`.

In the app, read the result the usual way:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> offerings </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-keyword)"> try</span><span style="color:var(--code-keyword)"> await</span><span style="color:var(--code-fg)"> Purchases.shared.</span><span style="color:var(--code-function)">offerings</span><span style="color:var(--code-punct)">()</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> paywallOffering </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings.current                                   </span><span style="color:var(--code-comment);font-style:italic">// targeted current offering</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">let</span><span style="color:var(--code-fg)"> onboarding </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-fg)"> offerings.</span><span style="color:var(--code-function)">currentOffering</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">forPlacement</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">onboarding_end</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-comment);font-style:italic"> // placement offering</span></span></code></pre></div>

## Experiments<a class="h-anchor" href="#experiments" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#experiments}

An experiment compares a control offering with one to three treatments. Each customer who joins keeps the same variant and gets its offering and placements. The results show 18 metrics per variant, such as conversion to paying and realized LTV per customer, with 95% intervals, the lift over the control and the chance to beat it.

Everything about experiments is on its own page: [How do I test offerings, prices, trials and paywalls with experiments?](/docs/guides/experiments)

## API<a class="h-anchor" href="#api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#api}

- **Audiences:** `/v2/projects/{project_id}/audiences`, with `actions/preview` and `filter_options`.
- **Rules:** `/v2/projects/{project_id}/targeting_rules`, with `actions/reorder` for the order (saved all at once) and `starts_at`, `ends_at` and `state` on each rule.
- **Viewers** see the rules, audiences and the default offering with no control that changes them; the API refuses their changes (403).
- **The default offering:** `POST /v2/projects/{project_id}/offerings/{offering_id}` with `{ "is_current": true }`.
- **Experiments:** `/v2/projects/{project_id}/experiments`. See [Experiments](/docs/guides/experiments#api).

See the [API reference](/docs/api/rest-v2#targeting).
