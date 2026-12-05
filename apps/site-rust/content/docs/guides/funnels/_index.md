+++
title = "How do I build a web-to-app funnel? | FullRevenue Docs"
description = "Build a multi-step funnel (questions, info, email, paywall, success) in the dashboard or with AI, publish it to a public URL, sell on Stripe Checkout, and see where\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "funnels"
path = "/docs/guides/funnels"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I build a web-to-app funnel? {#how-do-i-build-a-web-to-app-funnel}

Open **Funnels** in the dashboard and click **Create funnel**. A funnel is a few screens in a row, such as a quiz, a proof point, an email field, the plans and a success page. Edit the steps in the builder, check them in the live preview, and click **Publish**. The funnel then lives at a public URL such as `https://up.vocostar.com/pay/scanner/focus-quiz`. Visitors pay on Stripe Checkout and open the app with a [redemption link](/docs/guides/redemption-links). The **Analytics** tab shows where they drop off.

First finish the four steps in [Sell on the web with Stripe](/docs/guides/web-billing). A funnel's paywall step sells an offering's web products.

## Start a funnel<a class="h-anchor" href="#start-a-funnel" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#start-a-funnel}
- **New funnel from the starter**: a question, an info step, an email step, the paywall and the success step, in your web config's colours.
- **New blank funnel**: the paywall and the success step only.
- **Build with AI**: describe the funnel, such as "A fitness app for beginners with an email step before the paywall". See [Build with AI](#build-with-ai).

## The builder<a class="h-anchor" href="#the-builder" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-builder}
- **Steps** on the left: add, reorder, duplicate and delete steps.
- **Properties** in the middle: the selected step's texts and options, and the theme (colours and corner radius, with the presets Ink, Night, Ocean, Forest and Sunset).
- **Preview** on the right: the real page in a phone frame, showing the selected step with your web prices. Discount codes and payments only run on the public page.
- **Publish** (or **Publish changes**), **Unpublish**, the public URL with a copy button, and the **Analytics** tab.

Edits are saved as a draft. Visitors keep seeing the published copy until you publish again.

## Step types<a class="h-anchor" href="#step-types" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#step-types}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Type</th>
<th>What the visitor sees</th>
<th>Fields</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>question</code></td>
<td>A question with 1 to 8 answers</td>
<td><code>options</code> (<code>id</code>, <code>label</code>, optional <code>next</code>), <code>multiple</code>, <code>attribute</code>, <code>button_label</code></td>
</tr>
<tr>
<td><code>info</code></td>
<td>A short text, with an optional image</td>
<td><code>body</code>, <code>image_url</code> (https), <code>button_label</code></td>
</tr>
<tr>
<td><code>email</code></td>
<td>An email field</td>
<td><code>placeholder</code>, <code>required</code> (default true), <code>button_label</code></td>
</tr>
<tr>
<td><code>paywall</code></td>
<td>The offering's web plans and the pay button</td>
<td><code>offering</code>, <code>features</code>, <code>highlight_package</code>, <code>discount_id</code>, <code>allow_codes</code>, <code>button_label</code></td>
</tr>
<tr>
<td><code>success</code></td>
<td>The end page after payment</td>
<td><code>body</code>, <code>show_redemption</code></td>
</tr>
</tbody>
</table></div>

Every step has an `id`, a `type`, a `title` and an optional `subtitle`.

- **Questions.** A single-choice question moves on as soon as the visitor taps an answer. With `multiple: true` the visitor picks several and taps the button.
- **Email.** The address goes to Stripe Checkout as `customer_email` and becomes the customer's `$email` attribute. The redemption link is emailed there.
- **Paywall.** `offering` is the offering's lookup key, or null for the current offering. `features` are up to 8 bullet lines. `highlight_package` is the package selected first, such as `$rc_annual`. `discount_id` applies a [web discount](/docs/guides/web-discounts) without a code. `allow_codes` shows the code field.
- **Success.** Shown after payment. With `show_redemption`, it shows **Open the app** and the store buttons. A visitor who arrived with `?app_user_id=` sees that the purchase is linked to their account instead.

## The funnel JSON<a class="h-anchor" href="#the-funnel-json" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-funnel-json}
The builder edits a JSON document, the same one the API reads and writes:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">theme</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">background</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">#FFFFFF</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">text</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">#0A0A0A</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">accent</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">#0A0A0A</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">button_text</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">#FFFFFF</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">corner_radius</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> 0</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  "</span><span style="color:var(--code-property)">steps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">goal</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">question</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">What do you want to get done?</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">attribute</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">goal</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-property)">options</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">focus</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">label</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Focus on deep work</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">habits</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">label</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Build better habits</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">        {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">sleep</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">label</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Sleep better</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">next</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">sleep_tip</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      ]</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">info</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Your plan is ready</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">body</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">People with the same goal kept going 3 times longer with a daily plan.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">sleep_tip</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">info</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Better sleep starts tonight</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">body</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Most people fall asleep 15 minutes sooner in the first week.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">email</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">email</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Where should we send your plan?</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">placeholder</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">you@example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">required</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">paywall</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">paywall</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Unlock your full plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">offering</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">web</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">highlight_package</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">$rc_annual</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">      "</span><span style="color:var(--code-property)">features</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> [</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Your personal daily plan</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Reminders that adapt to you</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">allow_codes</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">button_label</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Continue</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> },</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">    {</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">success</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">success</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">You are in</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">body</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Open the app to start your plan.</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">show_redemption</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)"> true</span><span style="color:var(--code-punct)"> }</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">  ]</span></span>&#10;<span class="line"><span style="color:var(--code-punct)">}</span></span></code></pre></div>

**Rules checked on every save:**
- 1 to 30 steps. Step ids are unique, 1 to 40 lower-case letters, digits, `-` or `_`.
- Titles up to 120 characters. Subtitles and bodies up to 600. Button labels up to 40.
- Questions have 1 to 8 options with unique ids and labels up to 80 characters.
- Every `next` names a step that exists.
- Colours are `#RRGGBB`. `corner_radius` is 0 to 24. `image_url` is https.
- An `attribute` uses letters, digits and `_ . - $`.

**Rules checked before publishing:** exactly one paywall step and exactly one success step, the paywall before the success step, and the success step last. The funnel's `problems` list says what is missing, and **Publish** stays off until it is empty.

## Paths<a class="h-anchor" href="#paths" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#paths}
An answer can jump to another step: set the option's `next` to that step's id. Without `next`, the visitor goes to the next step in the list. In the example above, "Sleep better" skips to `sleep_tip`; the other answers go to `plan`. Paths work on single-choice questions. The back button returns along the path the visitor took.

## Answers become customer attributes<a class="h-anchor" href="#answers-become-customer-attributes" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#answers-become-customer-attributes}
Give a question an `attribute`, such as `goal`. When the visitor pays, the answer is saved on the customer under that name. Only the question's own option labels are saved, so a visitor cannot write free text into an attribute. Several answers are joined with ", ". Attributes reach the app's user when the purchase is [redeemed](/docs/guides/redemption-links), and they appear in webhooks' `subscriber_attributes` and in the dashboard. Use them to personalize the app after sign-up.

## Publish<a class="h-anchor" href="#publish" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#publish}
Click **Publish**, or call the API. A funnel needs a connected Stripe app to publish.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/funnels/fnl_7q2k9m4x1z8c/actions/publish</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

The public URL is `<pay base>/<project slug>/<funnel slug>`, or `https://<your domain>/<funnel slug>` with a [custom domain](/docs/guides/custom-domains). A funnel's slug is unique among the project's funnels and [purchase links](/docs/guides/purchase-links). The page takes the same query parameters as a purchase link: `?app_user_id=`, `?email=` and `?code=`. `utm_*` parameters are kept with the funnel's events. **Unpublish** takes the page down (404) and keeps the draft.

## Events<a class="h-anchor" href="#events" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#events}
The page records what each visitor does, once per page session:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Event</th>
<th>When</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>funnel_viewed</code></td>
<td>The visitor opens the funnel</td>
</tr>
<tr>
<td><code>step_viewed</code></td>
<td>A step appears</td>
</tr>
<tr>
<td><code>step_completed</code></td>
<td>The visitor finishes a step. A question carries the answer; a paywall the package; an email step only <code>provided</code> or <code>skipped</code>, never the address</td>
</tr>
<tr>
<td><code>checkout_started</code></td>
<td>The paywall starts a Stripe Checkout (recorded by the server)</td>
</tr>
<tr>
<td><code>purchase</code></td>
<td>The checkout is paid (recorded by the server)</td>
</tr>
</tbody>
</table></div>

### Webhooks and analytics tools<a class="h-anchor" href="#webhooks-and-analytics-tools" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#webhooks-and-analytics-tools}
Three of them can also go to your [webhooks](/docs/guides/webhooks) and [integrations](/docs/guides/integrations) as FullRevenue event types:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Event type</th>
<th>Filter value</th>
<th>Analytics event name</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>FUNNEL_VIEWED</code></td>
<td><code>funnel_viewed</code></td>
<td><code>fr_funnel_viewed</code></td>
</tr>
<tr>
<td><code>FUNNEL_STEP_COMPLETED</code></td>
<td><code>funnel_step_completed</code></td>
<td><code>fr_funnel_step_completed</code></td>
</tr>
<tr>
<td><code>FUNNEL_PURCHASE</code></td>
<td><code>funnel_purchase</code></td>
<td><code>fr_funnel_purchase</code></td>
</tr>
</tbody>
</table></div>

They are **opt-in**: only webhooks and integrations whose event filter names them receive them, so handlers that know only RevenueCat's event types never see them. Segment, Amplitude, Mixpanel and PostHog send them with the names above. Meta, Google Tag Manager, Branch and AppsFlyer send them to ad networks as web events, with the visitor's browser and ad click ids; see [Funnel events to ad networks](/docs/guides/integrations#funnel-events-to-ad-networks).

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/integrations/webhooks</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Funnels","url":"https://api.example.com/webhooks/funnels","event_types":["funnel_viewed","funnel_step_completed","funnel_purchase","initial_purchase"]}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

Each event carries `funnel_id`, `funnel_name`, `funnel_slug`, `session_id`, `step_id`, `step_type`, `step_index`, `answer`, the page's `utm_*` parameters, the ad click ids from the landing URL (`click_ids`), `store: STRIPE` and the environment. `FUNNEL_PURCHASE` adds `product_id`, `revenue_usd`, `currency` and the buyer's `app_user_id`. While an integration asks for funnel events, events also carry `page_url`, and while that integration is Meta or Branch, the visitor's `client_ip` and `client_user_agent` (deleted after 7 days); otherwise no visitor IP address is stored. Visitors with Global Privacy Control on (`Sec-GPC: 1`) get none of these and no `click_ids`. Each visitor gets an anonymous app user id (`$RCAnonymousID:…`) when the page loads, unless the URL had `?app_user_id=`. Their events and their purchase use the same id, so analytics tools see one user from the first view to the purchase. `session_id` also joins one visit's events. Full fields: [Webhook events](/docs/api/webhook-events#funnel_step_completed).

## Analytics<a class="h-anchor" href="#analytics" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#analytics}
The **Analytics** tab, or the API, shows the last 7, 30 or more days:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/funnels/fnl_7q2k9m4x1z8c/analytics?days=7</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">object</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">funnel_analytics</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">funnel_id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">fnl_7q2k9m4x1z8c</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">days</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">7</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">views</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">2</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">checkouts</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">purchases</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">conversion</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">0.5</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">revenue_usd</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">59.99</span><span style="color:var(--code-punct)">,</span></span>&#10;<span class="line"><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">steps</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">id</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">goal</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">type</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">question</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">title</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">What do you want to get done?</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">viewed</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">2</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">completed</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">drop_off</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">0.5</span><span style="color:var(--code-punct)">},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">],</span></span>&#10;<span class="line"><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-property)">daily</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:[{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">date</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">2026-09-30</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">views</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">2</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">purchases</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-constant)">1</span><span style="color:var(--code-punct)">},</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">…</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">]}</span></span></code></pre></div>

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Field</th>
<th>Meaning</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>views</code></td>
<td>Page sessions that opened the funnel</td>
</tr>
<tr>
<td><code>steps[].viewed</code>, <code>steps[].completed</code></td>
<td>Sessions that saw the step and finished it. For the success step, <code>completed</code> is purchases</td>
</tr>
<tr>
<td><code>steps[].drop_off</code></td>
<td>1 minus completed divided by viewed, from 0 to 1</td>
</tr>
<tr>
<td><code>checkouts</code></td>
<td>Sessions that started a Stripe Checkout</td>
</tr>
<tr>
<td><code>purchases</code></td>
<td>Paid checkouts</td>
</tr>
<tr>
<td><code>conversion</code></td>
<td>Purchases divided by views</td>
</tr>
<tr>
<td><code>revenue_usd</code></td>
<td>What the purchases paid, in US dollars</td>
</tr>
<tr>
<td><code>daily</code></td>
<td>Views and purchases per UTC day</td>
</tr>
</tbody>
</table></div>

`days` is 1 to 365 (default 30). The funnel list shows `views_30d` and `purchases_30d`.

## Build with AI<a class="h-anchor" href="#build-with-ai" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#build-with-ai}
Click **Build with AI** and describe the funnel: who it is for, the questions to ask and the offer. FullRevenue asks a language model for the funnel JSON, repairs what it can (ids, a missing paywall or success step, paths to steps that do not exist), checks it, and opens the result as a new funnel for you to edit. Nothing is published until you publish it.

It uses the same model and the same limits as [Generate with AI on paywalls](/docs/guides/paywalls#ai-on-a-self-hosted-server), shared between the two: one generation every 5 seconds and 60 a day per project, 100 a day per person, and 5,000 a day per server. On FullRevenue Cloud it works without setup. On a self-hosted server it needs `OPENAI_API_KEY` or `ANTHROPIC_API_KEY`; without one the button is hidden and the API answers 503.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/funnels/generate</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"prompt":"A sleep app quiz for people who wake up at night","app_name":"Drift"}</span><span style="color:var(--code-punct)">'</span></span></code></pre></div>

The answer is `{ "object": "funnel_generation", "draft": {…}, "fixes": ["added a success step"], "provider", "model" }`. Create a funnel from it with `POST /funnels` and `"draft"`.

## Use the API<a class="h-anchor" href="#use-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-the-api}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># Create from the starter, then change the draft and publish.</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/funnels</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-punct)"> '</span><span style="color:var(--code-string)">{"name":"Focus quiz"}</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> PATCH</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/funnels/fnl_7q2k9m4x1z8c</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Content-Type: application/json</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -d</span><span style="color:var(--code-string)"> @funnel-draft.json</span><span style="color:var(--code-comment);font-style:italic">   # {"draft": {"theme": {…}, "steps": […]}}</span></span>&#10;<span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-constant)"> -X</span><span style="color:var(--code-string)"> POST</span><span style="color:var(--code-punct)"> "$</span><span style="color:var(--code-string)">FULLREVENUE_URL/v2/projects/</span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">PROJECT_ID/funnels/fnl_7q2k9m4x1z8c/actions/publish</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-constant)"> -H</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">Authorization: Bearer </span><span style="color:var(--code-punct)">$</span><span style="color:var(--code-string)">SECRET_KEY</span><span style="color:var(--code-punct)">"</span></span></code></pre></div>

`POST /funnels` takes `name`, and optionally `slug`, `app_id`, `template` (`starter` or `blank`) or a full `draft`. A draft that breaks a rule answers 400 and names the field, such as `draft.theme.accent`. Every operation: [Extensions: Funnels](/docs/api/extensions#funnels).

## Not built yet<a class="h-anchor" href="#not-built-yet" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#not-built-yet}
- A/B tests of funnel steps, a template gallery, and image upload (use an https image URL).
- Adjust, Kochava, Singular, Tenjin and Airbridge do not get funnel events: they match people by mobile device ids, which a web visitor does not have.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Sell on the web with Stripe](/docs/guides/web-billing)
- [Purchase links](/docs/guides/purchase-links): one page with the plans, no steps
- [Redemption links](/docs/guides/redemption-links)
- [Web discounts](/docs/guides/web-discounts)
