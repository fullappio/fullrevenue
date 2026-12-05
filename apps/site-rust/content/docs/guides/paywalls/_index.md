+++
title = "Paywalls | FullRevenue Docs"
description = "Build a native paywall from a template, with the visual editor or with AI, translate it, publish it to an offering, and show it in your app with the paywall view in\u2026"
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "paywalls"
path = "/docs/guides/paywalls"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Paywalls {#paywalls}

A paywall is the screen that sells your offering. You build and change a paywall in the dashboard, and your app shows it with one view from the FullRevenue UI SDK, without an app release. FullRevenue serves paywalls in the format the RevenueCat SDKs also render natively (paywall components, also called Paywalls V2), so apps that keep RevenueCat's SDK show them too.

The dashboard has three ways to start, a visual editor, translations, and a server check that every published paywall decodes in the SDK.

<span class="shot stream doc-video"><iframe src="https://customer-fmxk2rh71xv35llp.cloudflarestream.com/fc337fd585bac5568eccf00313394e5c/iframe?poster=https%3A%2F%2Fup.vocostar.com%2Fvideos%2Ffullrevenue-paywalls-and-experiments.webp&preload=metadata" title="64-second tutorial: build a paywall from a template in FullRevenue and test it with an experiment" loading="lazy" allow="accelerometer; gyroscope; autoplay; encrypted-media; picture-in-picture; fullscreen" allowfullscreen></iframe></span>

*Watch the 1:04 walkthrough, or [on YouTube](https://www.youtube.com/watch?v=daXVK_4XD8I). [Watch page](https://up.vocostar.com/watch/fullrevenue-paywalls-and-experiments).*

## Start a paywall<a class="h-anchor" href="#start-a-paywall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#start-a-paywall}

Open **Paywalls** in the dashboard. You can start in three ways:

1. **Use a template.** The gallery has ten layouts, each built on a measured 2026 result. Filter by number of screens, purchase method (in-app or web), number of packages and number of tiers. The previews use your offering's packages. Pick a template, choose the offering, add your app name, accent colour, and Terms and Privacy links, and select **Create paywall**.
2. **Start from scratch.** You get a headline, your offering's packages and a purchase button to build on.
3. **Generate with AI.** Describe the app and the offer, for example "A calm sleep app, explain the 7-day trial, yearly first". You can add the app name and up to three brand colours. FullRevenue returns a paywall you can edit before you save it. This option shows only when a language model is configured (see [AI on a self-hosted server](#ai-on-a-self-hosted-server)).

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Template</th>
<th>What it does</th>
<th>Built on</th>
</tr>
</thead>
<tbody>
<tr>
<td>Trial timeline</td>
<td>Explains the free trial day by day, then two plans with yearly selected</td>
<td>A "how your free trial works" timeline: +23% trial starts (Blinkist)</td>
</tr>
<tr>
<td>Annual first</td>
<td>Benefits, then yearly and monthly with a savings badge</td>
<td>Yearly pre-selected: the yearly share of purchases went from 37% to 63% (Superwall)</td>
</tr>
<tr>
<td>Feature hero</td>
<td>A full-width image, five benefits with icons, plans side by side</td>
<td>Opening on value with 3 to 5 benefit lines</td>
</tr>
<tr>
<td>Free vs Pro</td>
<td>A short comparison table, then two plans</td>
<td>A simple paywall beat a long comparison chart by 111% (Superwall)</td>
</tr>
<tr>
<td>Minimal</td>
<td>A headline, your plans and one button</td>
<td>Plain plan names add 10% (Superwall)</td>
</tr>
<tr>
<td>Story pages</td>
<td>Three swipeable value pages before the plans</td>
<td>2 to 3 pages converted 37% better than one (Superwall 2026)</td>
</tr>
<tr>
<td>Limited offer</td>
<td>A countdown to the end of an offer, one plan, dark</td>
<td>Discount offers after a cancelled purchase made 17% of revenue (Superwall)</td>
</tr>
<tr>
<td>Tiers</td>
<td>Two tiers in tabs (Plus and Pro), two plans each</td>
<td>Tiers let a customer pick a level, then a period</td>
</tr>
<tr>
<td>Reviews</td>
<td>Rating, a user count and one review, then two plans</td>
<td>Reviews with price anchoring: +17% revenue per user (RevenueCat)</td>
</tr>
<tr>
<td>Web checkout</td>
<td>The button opens web checkout instead of the store sheet (iOS; see <a href="/docs/guides/web-billing#the-ios-sdks-web-checkout">web billing</a>)</td>
<td>Use it only where the store rules allow external purchases</td>
</tr>
</tbody>
</table></div>

## Edit a paywall<a class="h-anchor" href="#edit-a-paywall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#edit-a-paywall}

The editor has three columns:

- **Layers** on the left list every component. Select a layer to edit it. You can also drag it to a new place, move it with the arrow buttons, duplicate it or remove it. **Add** inserts any component type after the selected one, or inside it when the selection is a container.
- **The preview** in the middle shows the exact JSON your app gets, on a phone. Click any component in the preview to select it. Above the preview you choose the language, light or dark mode, whether the customer is eligible for an intro offer, and which package is selected.
- **Properties** on the right show the settings of the selected component.

Keyboard shortcuts: ⌘Z undoes and ⇧⌘Z redoes. In the layer list, ↑ and ↓ select, ⌥↑ and ⌥↓ move, ⌥→ moves into the stack above, ⌥← moves out, ⌘D duplicates and ⌫ removes.

What you can set, by component:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Component</th>
<th>Properties</th>
</tr>
</thead>
<tbody>
<tr>
<td>Text</td>
<td>Text per language, an intro-offer text, size, weight, alignment, colour (light and dark), background, font</td>
</tr>
<tr>
<td>Image</td>
<td>An uploaded image or a URL, a dark-mode image, fit or fill, size, rounded or circle mask, colour overlay</td>
</tr>
<tr>
<td>Icon</td>
<td>One of 44 built-in icons, size, colour, a circle or rounded background</td>
</tr>
<tr>
<td>Stack</td>
<td>Vertical, horizontal or overlay; alignment, distribution, spacing, padding, margin, size; a background colour, gradient or image; border, corner radius or pill, shadow, a badge</td>
</tr>
<tr>
<td>Package</td>
<td>Which of the offering's packages it sells, whether it is selected when the paywall opens, the card layout, and the border and background when selected</td>
</tr>
<tr>
<td>Purchase button</td>
<td>In-app purchase, web checkout or web product selection</td>
</tr>
<tr>
<td>Button</td>
<td>Restore purchases, close, open terms, privacy or a URL, Customer Center, offer code</td>
</tr>
<tr>
<td>Sticky footer</td>
<td>The bar pinned to the bottom (usually the purchase button)</td>
</tr>
<tr>
<td>Timeline</td>
<td>Steps with an icon, a title and a description; spacing; line and icon colours</td>
</tr>
<tr>
<td>Tabs</td>
<td>Tab names, the tab that opens first, buttons or a toggle, add and remove tabs</td>
</tr>
<tr>
<td>Carousel</td>
<td>Pages, peek, spacing, loop, auto-advance, page dots</td>
</tr>
<tr>
<td>Countdown</td>
<td>The end date and time, count from days, hours or minutes, the content after it ends</td>
</tr>
<tr>
<td>Video</td>
<td>A video URL, a poster image, autoplay, loop, muted, controls</td>
</tr>
<tr>
<td>Web view</td>
<td>An https URL shown inside the paywall</td>
</tr>
</tbody>
</table></div>

Texts can use variables that the device fills in, for example `{{ product.price_per_period }}`, `{{ product.price_per_month }}`, `{{ product.relative_discount }}` and `{{ product.offer_period_with_unit }}`. Inside a countdown you can use `{{ count_days_with_zero }}`, `{{ count_hours_with_zero }}`, `{{ count_minutes_with_zero }}` and `{{ count_seconds_with_zero }}`. Prices in the preview are sample values. The app shows the store's local price.

**Problems** above the preview lists anything the SDK would not decode or would show wrong, such as a text without a string, a video without a URL or a link that is not a URL. Select **Go to** to open the component. You cannot publish while there are errors.

The **JSON** tab shows what the SDK receives. You can paste JSON there, for example a paywall exported from another tool, and select **Repair** to fill in what is missing.

## Translate a paywall<a class="h-anchor" href="#translate-a-paywall" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#translate-a-paywall}

Open the **Localizations** tab. Add a language, then fill in its strings next to the default language. Empty cells show the default language's text in the app, so a paywall is never blank in a language you have not finished. Switch the language above the preview to check it. The SDK fills in the words around prices, such as "month" and "%d days", in the device's language for English, Spanish, French, German, Italian, Portuguese, Dutch, Russian, Japanese, Korean and Chinese.

## Save and publish<a class="h-anchor" href="#save-and-publish" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#save-and-publish}

- **Save draft** keeps your work. Apps never see a draft.
- **Publish** checks the paywall first. Then it sends the paywall to apps in the offerings response and in remote config, which iOS SDK 5.83 and later read.
- **Save a version** (in the ⋯ menu) keeps a named copy that you can restore into the draft later.
- **Unpublish** stops apps from receiving the paywall and keeps it as a draft.
- An offering has at most one paywall. A paywall needs an offering before it can be published.
- Apps fetch offerings at launch and when they come back to the foreground, so a change reaches them within one session.

## Show it in your app<a class="h-anchor" href="#show-it-in-your-app" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#show-it-in-your-app}

Add the FullRevenue UI SDK next to the FullRevenue SDK, then present the paywall. The UI SDK is built from RevenueCat's open-source paywall library, so its module is still called `RevenueCatUI` in code. `PaywallView()` shows the current offering's paywall; pass an offering to show another one.

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Platform</th>
<th>FullRevenue UI SDK</th>
</tr>
</thead>
<tbody>
<tr>
<td>iOS</td>
<td>Product <code>RevenueCatUI</code> of the Swift package <code>https://github.com/RevenueCat/purchases-ios</code> (<code>5.91.0</code>), or <code>pod 'RevenueCatUI', '5.91.0'</code></td>
</tr>
<tr>
<td>Android</td>
<td><code>implementation("com.revenuecat.purchases:purchases-ui:10.23.3")</code></td>
</tr>
<tr>
<td>React Native and Expo</td>
<td><code>npm install react-native-purchases-ui@npm:react-native-purchases-ui@10.10.2</code></td>
</tr>
<tr>
<td>Flutter</td>
<td><code>purchases_ui_flutter</code> from the git dependency <code>https://github.com/fullappio/purchases-flutter.git</code> (<code>path: purchases_ui_flutter</code>, <code>ref: 10.13.2-fullrevenue</code>)</td>
</tr>
</tbody>
</table></div>

Install lines for every platform are in the [SDK guides](/docs/sdks). Apps that keep RevenueCat's SDK use RevenueCat's UI library with the same code.

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-type)"> RevenueCatUI</span></span>&#10;<span class="line"></span>&#10;<span class="line"><span style="color:var(--code-fg)">.</span><span style="color:var(--code-function)">sheet</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">isPresented</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> $showPaywall</span><span style="color:var(--code-punct)">)</span><span style="color:var(--code-punct)"> {</span><span style="color:var(--code-function)"> PaywallView</span><span style="color:var(--code-punct)">()</span><span style="color:var(--code-punct)"> }</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Jetpack Compose, com.revenuecat.purchases:purchases-ui (package com.revenuecat.purchases.ui.revenuecatui)</span></span>&#10;<span class="line"><span style="color:var(--code-function)">PaywallDialog</span><span style="color:var(--code-fg)">(PaywallDialogOptions.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">().</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">())</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TSX</span><button type="button" class="copy" aria-label="Copy TSX code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="tsx"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// React Native, react-native-purchases-ui (the alias of react-native-purchases-ui)</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">import</span><span style="color:var(--code-fg)"> RevenueCatUI </span><span style="color:var(--code-keyword)">from</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">react-native-purchases-ui</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">;</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">await</span><span style="color:var(--code-fg)"> RevenueCatUI</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">presentPaywall</span><span style="color:var(--code-punct)">();</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Dart</span><button type="button" class="copy" aria-label="Copy Dart code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="dart"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Flutter, purchases_ui_flutter from the FullRevenue git dependency</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">await</span><span style="color:var(--code-type)"> RevenueCatUI</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">presentPaywall</span><span style="color:var(--code-fg)">()</span><span style="color:var(--code-punct)">;</span></span></code></pre></div>

## Images, fonts and icons<a class="h-anchor" href="#images-fonts-and-icons" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#images-fonts-and-icons}

Images and fonts are stored with your project. FullRevenue serves them from `/assets/{project_id}/...` on the host your apps talk to (`up.vocostar.com` on Cloud). They are cached for a year with an `ETag`, and on Cloud repeat downloads come from Cloudflare's edge cache. Upload images in the editor, or through the API with `POST /v2/projects/{project_id}/media_assets`. Upload fonts with `POST /v2/projects/{project_id}/fonts`.

### Icons<a class="h-anchor" href="#icons" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#icons}

Icon and timeline components use 55 built-in icons, served at `/assets/icons/{name}.png` (96 × 96, tinted by the SDK) and `/assets/icons/{name}.svg`. Their names: check, check_circle, x, star, sparkles, lock, unlock, bell, crown, shield, shield_check, zap, heart, gift, clock, calendar, calendar_check, cloud, infinity, chart, trending_up, users, user, download, camera, music, book, globe, moon, sun, flame, target, leaf, dumbbell, mic, image, wand, percent, tag, no_ads, sync, devices, headphones, trophy, credit_card, chat, pencil, search, wind, sliders, layers, smile, file_text, palette, rocket.

## AI on a self-hosted server<a class="h-anchor" href="#ai-on-a-self-hosted-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#ai-on-a-self-hosted-server}

FullRevenue Cloud generates paywalls with GPT-6 Luna through the [Vercel AI Gateway](https://vercel.com/docs/ai-gateway), so you need no key. On a self-hosted server, set one of these environment variables and restart. The server uses the first one it finds:

- `AI_GATEWAY_API_KEY`: a Vercel AI Gateway key. The model is `openai/gpt-6-luna` with medium reasoning, and FullRevenue AI uses the same model.
- `OPENAI_API_KEY`: OpenAI directly. The model is `gpt-6-luna`, and `OPENAI_BASE_URL` points it at any OpenAI-compatible server.
- `ANTHROPIC_API_KEY`: the model is `claude-sonnet-4-5`.

`FULLREVENUE_PAYWALL_MODEL` picks another model. With the gateway, give a gateway model id, such as `openai/gpt-6-sol`. `FULLREVENUE_PAYWALL_REASONING` sets the reasoning effort (`none`, `low`, `medium`, `high`).

Without a key, the dashboard hides "Generate with AI". Each project can generate one paywall every 5 seconds and 60 a day.

The model works in two steps. It first reads your description into a brief: plan order, the highlighted plan, the trial, the benefits and the look. Then it designs the paywall. A checker holds the design to the brief: plan order, trial wording, typed prices and text contrast. Problems go back to the model for a fix before you see the result. The result always decodes in the SDK. The dialog names the model that answered and lists what you still need to set up, such as the free trial on the yearly product in the stores.

## Use the API<a class="h-anchor" href="#use-the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-the-api}

Everything the editor does is in REST API v2. See the [API reference](/docs/api/rest-v2).

- Create from a template: `POST /v2/projects/{project_id}/paywalls` with `template_id` and `offering_id`. List the templates with `GET /v2/projects/{project_id}/paywall_templates`.
- Change the draft: `PATCH .../paywalls/{paywall_id}` (send the `revision` you read).
- Check without saving: `POST .../paywalls/validate` returns `errors` and `warnings`; with `repair: true` it also returns the repaired JSON.
- Publish: `POST .../paywalls/{paywall_id}/actions/publish`. It answers 422 with the first problem when the SDK could not render the paywall.
- Generate: `POST .../paywalls/generate` with a `prompt`.
- Versions: `POST .../versions`, `GET .../versions` and `POST .../versions/{version_id}/actions/restore`.

## What is not built yet<a class="h-anchor" href="#what-is-not-built-yet" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-is-not-built-yet}

- Multi-screen paywalls are pages in one screen (a carousel). Paywalls with several screens and navigation between them are served for their first screen only.
- You cannot drag components directly on the phone. Reorder them in the layer list.
- Video uploads are not stored with your project. A video component takes a URL.
- Exit offers and custom variables have no editor yet. They pass through the API.
