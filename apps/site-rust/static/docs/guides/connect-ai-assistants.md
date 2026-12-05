---
title: "Connect ChatGPT, Claude and other AI assistants"
description: "Connect FullRevenue to ChatGPT, Claude, Cursor or Claude Code with OAuth, choose what the assistant may do, and run setup, support and health checks from chat."
url: https://up.vocostar.com/docs/guides/connect-ai-assistants
---

# Connect ChatGPT, Claude and other AI assistants

FullRevenue has one connector for every assistant: `https://mcp.example.com/mcp`. It has 38 tools to set up your catalog, find customers, grant or extend access, cancel or refund, add and debug webhooks, check your store connections and read revenue. The same server is the FullRevenue plugin for ChatGPT and Codex and the FullRevenue connector for Claude.

> **FullRevenue today:** no hosted MCP server is deployed. `https://mcp.example.com/mcp` on this page stands for an MCP server you deploy yourself from [`crates/fr-mcp`](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp); on your own machine, run the `fullrevenue-mcp` binary over stdio instead.

[![Watch the 87-second demo of FullRevenue in ChatGPT](https://up.vocostar.com/videos/fullrevenue-chatgpt-demo.webp)](https://up.vocostar.com/videos/fullrevenue-chatgpt-demo.mp4)

*Watch the 87-second demo: a health check, a customer lookup, a 7-day grant, a new weekly plan, a webhook retry, and a refund that waits for your approval. It is also [on YouTube](https://www.youtube.com/watch?v=bq8JAlei4x8), and there is a [watch page](https://up.vocostar.com/watch/fullrevenue-chatgpt-demo).*

## Connect

| Assistant | Steps |
|---|---|
| Claude (claude.ai, Desktop, mobile) | Add a custom connector in Connectors settings and paste `https://mcp.example.com/mcp`. In Claude Code you can also install the plugin: `/plugin marketplace add fullappio/fullrevenue`, then `/plugin install fullrevenue@fullrevenue` |
| Claude Code | `claude mcp add --transport http fullrevenue https://mcp.example.com/mcp`, then `/mcp` to sign in |
| ChatGPT | Turn on developer mode in ChatGPT's settings, add an MCP connector with `https://mcp.example.com/mcp` and choose OAuth. After the directory listing is approved you can also search for FullRevenue |
| Codex | `codex plugin marketplace add fullappio/fullrevenue`, then install `fullrevenue` |
| Cursor and others | Add an MCP server of type streamable HTTP with the same URL |

The assistant opens a FullRevenue page where you sign in with your dashboard account, pick **one project**, and choose what it may do:

| Choice | The assistant can |
|---|---|
| **Read only** | Read the catalog, customers, events, transactions, webhooks and metrics |
| **Read and change** | Also create products, entitlements and offerings, grant and revoke access, set customer attributes, manage webhooks, delete a customer |
| **Money actions** (a separate checkbox) | Also extend, cancel and refund subscriptions and make Test Store purchases |

A first connection asks for read and change only. When you ask for a refund, the assistant tells you it needs the Money actions permission and asks you to approve it.

## What to ask

- "Set up monthly and annual Pro plans for my iOS and Android apps behind a `pro` entitlement."
- "Find the customer with email jane@example.com. Why don't they have access?"
- "Give user_42 Pro for 7 days."
- "Is everything connected? Did any webhook fail this week?"
- "What is my MRR and how did it change in 28 days?"

## Safety

- The assistant never needs, and no tool accepts, a store key, a password or an API key. Add those in the dashboard.
- The assistant asks you before it cancels, refunds or deletes. Check the customer and product it names.
- Cancel and refund work for Google Play subscriptions. Apple does not allow a server to refund or cancel: send the customer to https://reportaproblem.apple.com or extend their subscription.
- The connection is a secret API key named `OAuth: <app name>` limited to the project and the access you chose. Delete it under **API keys** in the dashboard to disconnect. It does not expire.

## Use your own key instead of OAuth

Send `Authorization: Bearer sk_...` with a secret key from **API keys**. Give the key only the permissions you want the assistant to have; a read-only key cannot change anything. For a self-hosted server, run `fullrevenue-mcp --http --url https://your-server`; see the [MCP server README](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp#connect).

## Related

- [Webhooks](https://up.vocostar.com/docs/guides/webhooks.md)
- [Going to production](https://up.vocostar.com/docs/guides/going-to-production.md)
- [Skills for coding agents](https://github.com/fullappio/fullrevenue)
- [RevenueCat MCP server, official and open source](https://up.vocostar.com/revenuecat-mcp): config blocks for six clients, the tool table and RevenueCat's own MCP server
