+++
title = "Connect ChatGPT, Claude and other AI assistants | FullRevenue Docs"
description = "Connect FullRevenue to ChatGPT, Claude, Cursor or Claude Code with OAuth, choose what the assistant may do, and run setup, support and health checks from chat."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "connect-ai-assistants"
path = "/docs/guides/connect-ai-assistants"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Connect ChatGPT, Claude and other AI assistants {#connect-chatgpt-claude-and-other-ai-assistants}

FullRevenue has one connector for every assistant: `https://mcp.example.com/mcp`. It has 38 tools to set up your catalog, find customers, grant or extend access, cancel or refund, add and debug webhooks, check your store connections and read revenue. The same server is the FullRevenue plugin for ChatGPT and Codex and the FullRevenue connector for Claude.

> **FullRevenue today:** no hosted MCP server is deployed. `https://mcp.example.com/mcp` on this page stands for an MCP server you deploy yourself from [`crates/fr-mcp`](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp); on your own machine, run the `fullrevenue-mcp` binary over stdio instead.

<span class="shot stream doc-video"><iframe src="https://customer-fmxk2rh71xv35llp.cloudflarestream.com/268e07161316f8ff9857a94fe1c7d195/iframe?poster=https%3A%2F%2Fup.vocostar.com%2Fvideos%2Ffullrevenue-chatgpt-demo.webp&preload=metadata" title="87-second demo: FullRevenue running a subscription app from ChatGPT" loading="lazy" allow="accelerometer; gyroscope; autoplay; encrypted-media; picture-in-picture; fullscreen" allowfullscreen></iframe></span>

*Watch the 87-second demo: a health check, a customer lookup, a 7-day grant, a new weekly plan, a webhook retry, and a refund that waits for your approval. It is also [on YouTube](https://www.youtube.com/watch?v=bq8JAlei4x8), and there is a [watch page](https://up.vocostar.com/watch/fullrevenue-chatgpt-demo).*

## Connect<a class="h-anchor" href="#connect" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#connect}

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Assistant</th>
<th>Steps</th>
</tr>
</thead>
<tbody>
<tr>
<td>Claude (claude.ai, Desktop, mobile)</td>
<td>Add a custom connector in Connectors settings and paste <code>https://mcp.example.com/mcp</code>. In Claude Code you can also install the plugin: <code>/plugin marketplace add fullappio/fullrevenue</code>, then <code>/plugin install fullrevenue@fullrevenue</code></td>
</tr>
<tr>
<td>Claude Code</td>
<td><code>claude mcp add --transport http fullrevenue https://mcp.example.com/mcp</code>, then <code>/mcp</code> to sign in</td>
</tr>
<tr>
<td>ChatGPT</td>
<td>Turn on developer mode in ChatGPT's settings, add an MCP connector with <code>https://mcp.example.com/mcp</code> and choose OAuth. After the directory listing is approved you can also search for FullRevenue</td>
</tr>
<tr>
<td>Codex</td>
<td><code>codex plugin marketplace add fullappio/fullrevenue</code>, then install <code>fullrevenue</code></td>
</tr>
<tr>
<td>Cursor and others</td>
<td>Add an MCP server of type streamable HTTP with the same URL</td>
</tr>
</tbody>
</table></div>

The assistant opens a FullRevenue page where you sign in with your dashboard account, pick **one project**, and choose what it may do:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Choice</th>
<th>The assistant can</th>
</tr>
</thead>
<tbody>
<tr>
<td><strong>Read only</strong></td>
<td>Read the catalog, customers, events, transactions, webhooks and metrics</td>
</tr>
<tr>
<td><strong>Read and change</strong></td>
<td>Also create products, entitlements and offerings, grant and revoke access, set customer attributes, manage webhooks, delete a customer</td>
</tr>
<tr>
<td><strong>Money actions</strong> (a separate checkbox)</td>
<td>Also extend, cancel and refund subscriptions and make Test Store purchases</td>
</tr>
</tbody>
</table></div>

A first connection asks for read and change only. When you ask for a refund, the assistant tells you it needs the Money actions permission and asks you to approve it.

## What to ask<a class="h-anchor" href="#what-to-ask" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-to-ask}

- "Set up monthly and annual Pro plans for my iOS and Android apps behind a `pro` entitlement."
- "Find the customer with email [jane@example.com](mailto:jane@example.com). Why don't they have access?"
- "Give user_42 Pro for 7 days."
- "Is everything connected? Did any webhook fail this week?"
- "What is my MRR and how did it change in 28 days?"

## Safety<a class="h-anchor" href="#safety" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#safety}

- The assistant never needs, and no tool accepts, a store key, a password or an API key. Add those in the dashboard.
- The assistant asks you before it cancels, refunds or deletes. Check the customer and product it names.
- Cancel and refund work for Google Play subscriptions. Apple does not allow a server to refund or cancel: send the customer to [https://reportaproblem.apple.com](https://reportaproblem.apple.com) or extend their subscription.
- The connection is a secret API key named `OAuth: <app name>` limited to the project and the access you chose. Delete it under **API keys** in the dashboard to disconnect. It does not expire.

## Use your own key instead of OAuth<a class="h-anchor" href="#use-your-own-key-instead-of-oauth" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#use-your-own-key-instead-of-oauth}

Send `Authorization: Bearer sk_...` with a secret key from **API keys**. Give the key only the permissions you want the assistant to have; a read-only key cannot change anything. For a self-hosted server, run `fullrevenue-mcp --http --url https://your-server`; see the [MCP server README](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp#connect).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}

- [Webhooks](/docs/guides/webhooks)
- [Going to production](/docs/guides/going-to-production)
- [Skills for coding agents](https://github.com/fullappio/fullrevenue)
- [RevenueCat MCP server, official and open source](https://up.vocostar.com/revenuecat-mcp): config blocks for six clients, the tool table and RevenueCat's own MCP server
