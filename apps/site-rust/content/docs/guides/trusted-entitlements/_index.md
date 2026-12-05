+++
title = "How do Trusted Entitlements (response signing) work with FullRevenue?"
description = "With FULLREVENUE_SIGNING_KEY set, FullRevenue signs every SDK response the way the RevenueCat SDKs verify."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "trusted-entitlements"
path = "/docs/guides/trusted-entitlements"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do Trusted Entitlements (response signing) work with FullRevenue? {#how-do-trusted-entitlements-response-signing-work-with-fullrevenue}

The RevenueCat SDKs can check that each response really came from the server, by verifying an Ed25519 signature against a public key built into the SDK. FullRevenue signs its responses in exactly that format when you set `FULLREVENUE_SIGNING_KEY`. **The stock SDK only trusts RevenueCat's key**, so against FullRevenue it reports verification `FAILED`. Turn verification off in the stock SDK, or use a FullRevenue fork that trusts your key.

## What each setup gives you<a class="h-anchor" href="#what-each-setup-gives-you" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-each-setup-gives-you}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>App uses</th>
<th>Server</th>
<th>Result</th>
</tr>
</thead>
<tbody>
<tr>
<td>Stock RevenueCat SDK, verification <code>DISABLED</code></td>
<td>any</td>
<td>No check. Everything works. <strong>Recommended for proxy mode</strong></td>
</tr>
<tr>
<td>Stock SDK, <code>INFORMATIONAL</code> (the iOS and Android default)</td>
<td>any</td>
<td>Entitlements work, but each carries <code>verification: FAILED</code> and the SDK logs an error</td>
</tr>
<tr>
<td>Stock SDK, <code>ENFORCED</code></td>
<td>any</td>
<td>Every request fails. Never use it against FullRevenue</td>
</tr>
<tr>
<td>FullRevenue fork (official build)</td>
<td>FullRevenue Cloud</td>
<td><code>VERIFIED</code></td>
</tr>
<tr>
<td>FullRevenue fork built with your public key</td>
<td>your server with <code>FULLREVENUE_SIGNING_KEY</code></td>
<td><code>VERIFIED</code></td>
</tr>
</tbody>
</table></div>

Defaults of the stock SDKs: iOS and Android are informational; Unity defaults to informational in the Inspector; Capacitor passes no mode, so the native default applies; React Native, Flutter and Kotlin Multiplatform default to disabled; Cordova has no setting and logs the failure; purchases-js does not verify. Each [SDK guide](/docs/sdks) shows the exact setting. RevenueCat describes the feature in its [Trusted Entitlements docs](https://www.revenuecat.com/docs/customers/trusted-entitlements).

## Turn signing on in your server<a class="h-anchor" href="#turn-signing-on-in-your-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#turn-signing-on-in-your-server}
1. Generate a key pair in a checkout of the server repository:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> tsx</span><span style="color:var(--code-string)"> scripts/signing-keygen.ts</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>FULLREVENUE_SIGNING_KEY=3q2+7w...base64 of a 32-byte seed...=</span></span>&#10;<span class="line"><span>public key: ZzwPxGlon0E8ErpDh9QAH0Jh6+E6D6qufvTSetXZY9Y=</span></span></code></pre></div><ol start="2"> <li>Give the first line to the server as an environment variable, and keep it in your password manager. See <a href="/docs/guides/self-hosting#set-the-signing-key">Self-hosting</a>. Anyone with the seed can sign responses your apps trust.</li> <li>Restart and check the public key:</li> </ol><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> http://localhost:8787/.well-known/fullrevenue-signing-key</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">algorithm</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Ed25519</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">public_key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">ZzwPxGlon0E8ErpDh9QAH0Jh6+E6D6qufvTSetXZY9Y=</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">encoding</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">base64</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">header</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">X-Signature</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">docs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">https://up.vocostar.com/docs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>Without a key this answers 404 and responses are not signed.

## What gets signed<a class="h-anchor" href="#what-gets-signed" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-gets-signed}
Every 2xx and 3xx response under `/v1` and `/rcbilling` carries an `X-Signature` header. The SDK sends a random `X-Nonce` with requests it verifies, and the nonce is part of the signed message. The value is base64 of 180 bytes, the layout the iOS and Android SDKs verify (`apps/server/src/services/signing.ts`):

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Bytes</th>
<th>Content</th>
</tr>
</thead>
<tbody>
<tr>
<td>0 to 31</td>
<td>An intermediate Ed25519 public key</td>
</tr>
<tr>
<td>32 to 35</td>
<td>The intermediate key's expiry, in days since 1970-01-01, little-endian</td>
</tr>
<tr>
<td>36 to 99</td>
<td>The root key's signature over the expiry and the intermediate key</td>
</tr>
<tr>
<td>100 to 115</td>
<td>A random salt</td>
</tr>
<tr>
<td>116 to 179</td>
<td>The intermediate key's signature over the message</td>
</tr>
</tbody>
</table></div>

The message is the salt, the API key, the nonce, the request path, the `X-Post-Params-Hash` and `X-Headers-Hash` request headers, the `X-RevenueCat-Request-Time` and `X-RevenueCat-ETag` response headers, and the body. The server makes a new intermediate key every 30 days (7 days before the old one expires) and keeps it in memory; only the root seed is configured.

The server's contract tests check this format against real RevenueCat signatures published in the purchases-ios test suite, and check that tampered bodies, nonces, paths, keys and expired intermediate keys are rejected.

## Verify against your own server<a class="h-anchor" href="#verify-against-your-own-server" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#verify-against-your-own-server}
The official forks trust FullRevenue Cloud's public key (`gXdn2hmqR/TbdtQwK02laE0YgFz0Rtf918LICLrgZhg=`). A self-hosted server cannot sign with that key. To get `VERIFIED` against your own server, build the forks with your public key and, optionally, your host. The fork pipeline in the server repository does it:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-comment);font-style:italic"># In a checkout of fullappio/fullrevenue, with the fork repositories cloned next to it.</span></span>&#10;<span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> tsx</span><span style="color:var(--code-string)"> scripts/forks/apply.ts</span><span style="color:var(--code-constant)"> --all</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --var</span><span style="color:var(--code-string)"> apiHost=https://fullrevenue.example.com</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --var</span><span style="color:var(--code-string)"> signingPublicKey=ZzwPxGlon0E8ErpDh9QAH0Jh6+E6D6qufvTSetXZY9Y=</span></span>&#10;<span class="line"><span style="color:var(--code-comment);font-style:italic"># or: FULLREVENUE_FORK_API_HOST=... FULLREVENUE_FORK_SIGNING_PUBLIC_KEY=... pnpm tsx scripts/forks/apply.ts --all</span></span></code></pre></div>

Then build and ship those SDK builds. Rotating the root key means shipping new SDK builds, because the key is compiled into the app. Choose it once and guard it.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Why does the SDK report signature verification FAILED?](/docs/help/signature-verification-failed)
- [How do I connect my app?](/docs/getting-started/connect-your-app)
- [SDK endpoints: response signing](/docs/api/sdk-endpoints)
