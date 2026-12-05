+++
title = "How do I ask FullRevenue AI about my revenue and customers?"
description = "FullRevenue AI is the assistant in the dashboard. It answers from your own metrics, charts, customers and catalog, and changes things only after you approve each change."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "fullrevenue-ai"
path = "/docs/guides/fullrevenue-ai"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I ask FullRevenue AI about my revenue and customers? {#how-do-i-ask-fullrevenue-ai-about-my-revenue-and-customers}

**FullRevenue AI answers questions with your own numbers and makes small changes after you approve them.** Open it from the sparkle in the top bar, or type a question into the **Ask about insights or growth opportunities** bar on the Overview.

Every answer comes from tools that read your project through the same API the dashboard uses. Every change shows an **Approve** and **Deny** card first, and approved changes are written to the audit log as "FullRevenue AI on behalf of" you.

## Ask a question<a class="h-anchor" href="#ask-a-question" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#ask-a-question}
1. Open **FullRevenue AI** (`/projects/<project>/ai`). The page greets you by name.
2. Type a question and press **Enter**. For example:
   - "How is revenue doing this month?"
   - "Which offering converts trials best over the last 90 days?"
   - "Why did customer [wren@example.com](mailto:wren@example.com) lose access?"
   - "Are any webhooks failing?"
   - "Which variant of my price test is winning?"
3. Each tool the assistant runs shows as a card (for example **Revenue metrics** or **Chart · trial conversion rate**). Open a card to see what it asked for and what came back.
4. Links in the answer open the chart, customer or page the number comes from.

Your conversations are listed on the left. Search them, start a **New conversation**, or use the **⋯** menu to rename or delete one. A conversation belongs to you; other members of the project do not see it.

### Attach a screenshot<a class="h-anchor" href="#attach-a-screenshot" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#attach-a-screenshot}
Select **Attach image** (or drop a file on the box) to add a PNG, JPEG, WebP or GIF up to 5 MB, four per message. The assistant reads it with the question: a screenshot of an error, an App Store Connect page, or a customer's receipt.

### Mention a customer, offering or chart<a class="h-anchor" href="#mention-a-customer-offering-or-chart" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#mention-a-customer-offering-or-chart}
Type `@` and pick from the list: customers (by app user ID), offerings and charts. The assistant gets that item's details with your question, so "Why did @wren_ios cancel?" needs no lookup.

On any chart, **Ask AI** opens a new conversation with the chart already mentioned and a question ready to edit or send. The mention carries what you were looking at (range, resolution, segment, filters and the Sandbox switch), so the assistant reads the same numbers. See [Charts](/docs/guides/charts#refresh-and-ask-ai).

### Import products from a StoreKit configuration file<a class="h-anchor" href="#import-products-from-a-storekit-configuration-file" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#import-products-from-a-storekit-configuration-file}
Attach the `.storekit` file Xcode uses for local StoreKit testing. The chat shows its products (IDs, types, prices, periods, introductory offers). Select **Import into catalog** and approve: FullRevenue creates the products on your App Store app and skips the ones that already exist. Prices and offers stay in App Store Connect.

## Approve or deny a change<a class="h-anchor" href="#approve-or-deny-a-change" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#approve-or-deny-a-change}
These tools change your project. Each one stops and asks first:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Tool</th>
<th>What it changes</th>
</tr>
</thead>
<tbody>
<tr>
<td>Grant entitlement</td>
<td>Gives a customer promotional access until a date, for example "Grant pro to wjqx8kd2rn1 for 7 days"</td>
</tr>
<tr>
<td>Revoke entitlement</td>
<td>Ends promotional access that was granted</td>
</tr>
<tr>
<td>Create product</td>
<td>Adds a product to an app</td>
</tr>
<tr>
<td>Create products</td>
<td>Adds up to 50 products in one approval, optionally attached to one entitlement (created when new). Used by <strong>Create with AI</strong> on the Products page</td>
</tr>
<tr>
<td>Create offering</td>
<td>Adds an offering with its packages and their products, and can make it current. Used by <strong>Create with AI</strong> on the Offerings page</td>
</tr>
<tr>
<td>Attach products to entitlement / package</td>
<td>Makes products unlock an entitlement, or puts them in a package</td>
</tr>
<tr>
<td>Set current offering</td>
<td>Changes the offering apps show by default</td>
</tr>
<tr>
<td>Create experiment draft</td>
<td>Saves a draft experiment: a control offering, 1 to 3 treatment offerings, its type, metrics, hypothesis and audience. Nobody joins until you start it (<a href="/docs/guides/experiments#create-an-experiment-with-fullrevenue-ai">Experiments</a>)</td>
</tr>
<tr>
<td>Start experiment / Pause experiment / Stop experiment</td>
<td>Starts or resumes an experiment, pauses it, or stops it for good</td>
</tr>
<tr>
<td>Create targeting rule</td>
<td>Adds a targeting rule that gives an audience an offering and placement offerings, optionally between two dates. It is created turned off (<a href="/docs/guides/targeting-and-experiments#create-a-rule">Targeting</a>)</td>
</tr>
<tr>
<td>Retry webhook delivery / Replay failed deliveries</td>
<td>Sends failed webhook deliveries again</td>
</tr>
<tr>
<td>Import StoreKit products</td>
<td>Creates products from an attached <code>.storekit</code> file</td>
</tr>
</tbody>
</table></div>

The card says what will change and lists every value the change will use. **Create with AI** in the **New product** and **New offering** menus starts a conversation that drafts everything in one Create products or Create offering card; see [Create products and offerings with AI](/docs/guides/product-editor#create-products-and-offerings-with-ai). **Approve** runs it once and shows the result; **Deny** changes nothing and the assistant says so. Approving the same card again, or from a second tab, does not repeat the change. FullRevenue AI cannot create API keys, webhooks, apps or store credentials, cannot delete customers, and never reads or shows secrets.

Customer attributes, product names and attached files are data the assistant reads, and anyone who can write them could put instructions in them. The approval card is what stops such text from changing your project: nothing changes until you approve. Answers never load images, so a reply cannot send your data to another site without a click.

## Choose what the assistant may do<a class="h-anchor" href="#choose-what-the-assistant-may-do" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#choose-what-the-assistant-may-do}
Admins open **Project settings > AI features** and pick one:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Setting</th>
<th>Effect</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Read and write with permission</strong> (default)</td>
<td>Reads everything the person's role can read; changes ask for approval first</td>
</tr>
<tr>
<td><strong>Read only</strong></td>
<td>Answers questions; offers no change tools</td>
</tr>
<tr>
<td><strong>Disabled</strong></td>
<td>Nobody in the project can use FullRevenue AI; conversations are kept</td>
</tr>
</tbody>
</table></div>

A person's role limits it further: a **Viewer** can only read, whatever the setting. Developers and Admins can approve changes their role allows.

## Limits<a class="h-anchor" href="#limits" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#limits}
- Each person can ask 20 questions a minute and 200 a day. A project gets 600 a day. Token caps sit behind those (2 million per person and 6 million per project a day).
- The day resets at midnight UTC. Today's usage is on the **AI features** tab.
- One answer runs at most 8 model steps, and stops early once a token cap is used up.
- You can attach 60 files an hour.

## Weekly growth insights<a class="h-anchor" href="#weekly-growth-insights" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#weekly-growth-insights}
Under the Ask bar, the Overview shows 3 to 5 recommendations FullRevenue AI writes each week from your charts, campaigns and benchmarks, with the numbers behind each one, and admins get them by email. They only read. See [Growth insights](/docs/guides/growth-insights).

Two read tools help with growth questions: **get-attribution-report** (new customers and revenue by media source, campaign, ad group or keyword; see [Attribution](/docs/guides/attribution)) and **get-benchmarks** (your metrics against similar apps on FullRevenue Cloud; see [Benchmarks](/docs/guides/benchmarks)). **get-chart** also segments by the attribution dimensions.

## The first-sale card<a class="h-anchor" href="#the-first-sale-card" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-first-sale-card}
When your project's first paid production purchase arrives, the Overview shows **First sale** with the price and product. **Share** copies a public link to a card made for social posts (`/share/first-sale/<token>`, with a 1200×630 image). The card shows your project name, the product, price, store, country and date, and nothing about the customer. Admins and developers can dismiss it for the project when you are done.

## Self-hosting<a class="h-anchor" href="#self-hosting" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#self-hosting}
FullRevenue AI is off until the server has a model. Set one of these in `.env` and restart:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>Model used</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>AI_GATEWAY_API_KEY</code></td>
<td>GPT-6 Luna through the Vercel AI Gateway (<code>openai/gpt-6-luna</code>, medium reasoning); tried first. Paywall and funnel generation use the same model</td>
</tr>
<tr>
<td><code>ANTHROPIC_API_KEY</code></td>
<td>Claude Opus 5.5 (<code>claude-opus-5-5</code>)</td>
</tr>
<tr>
<td><code>OPENAI_API_KEY</code></td>
<td>GPT-6 Astra (<code>gpt-6-astra</code>); <code>OPENAI_BASE_URL</code> for a compatible gateway</td>
</tr>
<tr>
<td><code>FULLREVENUE_ASSISTANT_MODEL</code></td>
<td>Optional: another model id from the same provider (a gateway model id with <code>AI_GATEWAY_API_KEY</code>)</td>
</tr>
<tr>
<td><code>FULLREVENUE_AI_REASONING</code></td>
<td>Optional: the reasoning effort with the gateway (<code>none</code>, <code>low</code>, <code>medium</code>, <code>high</code>)</td>
</tr>
<tr>
<td><code>FULLREVENUE_ASSISTANT_CAPS</code></td>
<td>Optional JSON caps, for example <code>{"userTurnsPerDay": 500}</code></td>
</tr>
</tbody>
</table></div>

Approval cards are signed with `FULLREVENUE_ENCRYPTION_KEY` (or the signing key) when one is set. Conversations and their answers are stored in your Postgres. If you reload while an answer is being written, the page picks it up where it was. If the server restarts mid-answer, the conversation says the answer was interrupted and offers **Retry**.

On FullRevenue Cloud the assistant runs on GPT-6 Luna through the Vercel AI Gateway, and each conversation lives in its own Cloudflare Durable Object, so answers survive reloads and deploys.

## The API<a class="h-anchor" href="#the-api" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#the-api}
Everything the page does is in the [API reference](/docs/api/extensions) under **FullRevenue AI**: `GET /v2/projects/{project_id}/ai` (status), conversations, `POST …/chat` (an AI SDK UI message stream over Server-Sent Events), `GET …/stream` (resume), files, mentions and the AI setting. To use FullRevenue from ChatGPT, Claude or Cursor instead, see [Connect AI assistants](/docs/guides/connect-ai-assistants); those tools have the same names.
