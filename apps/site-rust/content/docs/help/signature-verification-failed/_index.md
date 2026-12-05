+++
title = "Why does the SDK report signature verification FAILED in proxy mode?"
description = "The stock RevenueCat SDK checks responses against RevenueCat's signing key, which FullRevenue cannot use. Turn verification off, or build the SDK forks with your own key."
template = "doc-help.html"
sort_by = "none"

[extra]
section = "help"
slug = "signature-verification-failed"
path = "/docs/help/signature-verification-failed"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# Why does the SDK report signature verification FAILED in proxy mode? {#why-does-the-sdk-report-signature-verification-failed-in-proxy-mode}

The stock RevenueCat SDK trusts only RevenueCat's response-signing key, and FullRevenue cannot sign with it. So when entitlement verification is on, every FullRevenue response reads as `FAILED`. Access is still granted in the default informational mode, and nothing breaks. The fix is to turn verification off in the app, or to use the FullRevenue SDK forks built with your own server's key. **Never use ENFORCED mode with the stock SDK against FullRevenue**: it would reject every response.

RevenueCat calls this feature Trusted Entitlements. Its modes are disabled, informational and enforced ([RevenueCat docs](https://www.revenuecat.com/docs/customers/trusted-entitlements)).

## What each SDK does by default<a class="h-anchor" href="#what-each-sdk-does-by-default" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-each-sdk-does-by-default}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>SDK</th>
<th>Default mode</th>
<th>What you see</th>
<th>Fix with the stock SDK</th>
</tr>
</thead>
<tbody>
<tr>
<td>iOS, Android (native)</td>
<td>Informational</td>
<td>A logged verification failure; access is still granted; <code>EntitlementInfos.verification</code> is <code>FAILED</code></td>
<td>Set the mode to disabled</td>
</tr>
<tr>
<td>Unity</td>
<td>Informational</td>
<td>Same as native</td>
<td>Set <strong>Entitlement Verification Mode</strong> to <strong>Disabled</strong> on the Purchases component in the Inspector</td>
</tr>
<tr>
<td>Capacitor</td>
<td>None passed, so the native default applies (informational)</td>
<td>Same as native</td>
<td>Pass <code>ENTITLEMENT_VERIFICATION_MODE.DISABLED</code> to <code>configure</code></td>
</tr>
<tr>
<td>React Native, Flutter, Kotlin Multiplatform</td>
<td>Disabled</td>
<td>Nothing</td>
<td>Nothing to do</td>
</tr>
<tr>
<td>Cordova</td>
<td>No option</td>
<td>A logged verification failure; access is still granted</td>
<td>Nothing you can change; ignore the log line</td>
</tr>
<tr>
<td>Web (purchases-js)</td>
<td>Does not verify</td>
<td>Nothing</td>
<td>Nothing to do</td>
</tr>
</tbody>
</table></div>

## Turn verification off<a class="h-anchor" href="#turn-verification-off" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#turn-verification-off}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Swift</span><button type="button" class="copy" aria-label="Copy Swift code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="swift"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// iOS: Point the SDK at your FullRevenue server; nothing else in the app changes.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">string</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://fullrevenue.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)!</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> Configuration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">withAPIKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  .</span><span style="color:var(--code-function)">with</span><span style="color:var(--code-punct)">(</span><span style="color:var(--code-function)">entitlementVerificationMode</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> .disabled</span><span style="color:var(--code-punct)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-punct)">())</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Kotlin</span><button type="button" class="copy" aria-label="Copy Kotlin code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="kotlin"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Android: Point the SDK at your FullRevenue server; nothing else in the app changes.</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.proxyURL </span><span style="color:var(--code-punct)">=</span><span style="color:var(--code-function)"> URL</span><span style="color:var(--code-fg)">(</span><span style="color:var(--code-string)">"https://fullrevenue.example.com"</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">Purchases.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-fg)">(</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">  PurchasesConfiguration.</span><span style="color:var(--code-function)">Builder</span><span style="color:var(--code-fg)">(context, </span><span style="color:var(--code-string)">"goog_..."</span><span style="color:var(--code-fg)">)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">entitlementVerificationMode</span><span style="color:var(--code-fg)">(EntitlementVerificationMode.DISABLED)</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">    .</span><span style="color:var(--code-function)">build</span><span style="color:var(--code-fg)">()</span></span>&#10;<span class="line"><span style="color:var(--code-fg)">)</span></span></code></pre></div>

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">TypeScript</span><button type="button" class="copy" aria-label="Copy TypeScript code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="ts"><code><span class="line"><span style="color:var(--code-comment);font-style:italic">// Capacitor: Point the SDK at your FullRevenue server; nothing else in the app changes.</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">setProxyURL</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-property)"> url</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">https://fullrevenue.example.com</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)"> });</span></span>&#10;<span class="line"><span style="color:var(--code-keyword)">await</span><span style="color:var(--code-fg)"> Purchases</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-function)">configure</span><span style="color:var(--code-punct)">({</span><span style="color:var(--code-property)"> apiKey</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)"> "</span><span style="color:var(--code-string)">appl_...</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-property)"> entitlementVerificationMode</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-fg)"> ENTITLEMENT_VERIFICATION_MODE</span><span style="color:var(--code-punct)">.</span><span style="color:var(--code-fg)">DISABLED </span><span style="color:var(--code-punct)">});</span></span></code></pre></div>

On React Native, Flutter and Kotlin Multiplatform, leave the mode at its default. If your code sets it to informational, remove that line.

## Get VERIFIED instead: sign with your own key<a class="h-anchor" href="#get-verified-instead-sign-with-your-own-key" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#get-verified-instead-sign-with-your-own-key}
FullRevenue can sign responses exactly the way the SDKs check them. It signs every 2xx and 3xx response under `/v1` and `/rcbilling` when `FULLREVENUE_SIGNING_KEY` is set. For your app to accept those signatures, the SDK must carry your public key, which means building the forks.

1. **Make a key pair** in a checkout of the server repo:
   <div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> tsx</span><span style="color:var(--code-string)"> scripts/signing-keygen.ts</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Text</span><button type="button" class="copy" aria-label="Copy Text code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="text"><code><span class="line"><span>FULLREVENUE_SIGNING_KEY=&#x3C;base64 private seed></span></span>&#10;<span class="line"><span>public key: &#x3C;base64 public key></span></span></code></pre></div><ol start="2"> <li><strong>Give the server the private seed</strong> as the <code>FULLREVENUE_SIGNING_KEY</code> environment variable, and restart it. Keep it out of every repository.</li> <li><strong>Check the public key</strong> the server now serves:</li> </ol><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">curl</span><span style="color:var(--code-constant)"> -s</span><span style="color:var(--code-string)"> https://fullrevenue.example.com/.well-known/fullrevenue-signing-key</span></span></code></pre></div><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">JSON</span><button type="button" class="copy" aria-label="Copy JSON code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="json"><code><span class="line"><span style="color:var(--code-punct)">{</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">algorithm</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">Ed25519</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">public_key</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">ZzwPxGlon0E8ErpDh9QAH0Jh6+E6D6qufvTSetXZY9Y=</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">encoding</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">base64</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">header</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">X-Signature</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">,</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-property)">docs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">:</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-string)">https://up.vocostar.com/docs</span><span style="color:var(--code-punct)">"</span><span style="color:var(--code-punct)">}</span></span></code></pre></div>Without a key it answers 404 with "Response signing is not configured on this server." 4. <strong>Build the forks with your host and key:</strong><div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">pnpm</span><span style="color:var(--code-string)"> tsx</span><span style="color:var(--code-string)"> scripts/forks/apply.ts</span><span style="color:var(--code-constant)"> --var</span><span style="color:var(--code-string)"> apiHost=https://fullrevenue.example.com</span><span style="color:var(--code-constant)"> --var</span><span style="color:var(--code-string)"> signingPublicKey=</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-string)">your</span><span style="color:var(--code-string)"> public</span><span style="color:var(--code-string)"> ke</span><span style="color:var(--code-fg)">y</span><span style="color:var(--code-punct)">></span></span></code></pre></div>You can also set <code>FULLREVENUE_FORK_API_HOST</code> and <code>FULLREVENUE_FORK_SIGNING_PUBLIC_KEY</code>. Then build the fork for your platform and ship it in your app. 5. <strong>Turn verification back on</strong> (informational) in the app, and check that <code>verification</code> reads <code>VERIFIED</code>.

The official FullRevenue forks trust FullRevenue Cloud's key (`gXdn2hmqR/TbdtQwK02laE0YgFz0Rtf918LICLrgZhg=`). A self-hosted server cannot sign with that key, so the official builds still report `FAILED` against your server. The FullRevenue SDKs are published for every platform (2026-10-02); install lines are in the [SDK guides](/docs/sdks). Full details are in [Trusted Entitlements](/docs/guides/trusted-entitlements).

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Trusted Entitlements](/docs/guides/trusted-entitlements)
- [Connect your app](/docs/getting-started/connect-your-app)
- [SDK changes when migrating](/docs/migrate/sdk-changes)
- [Blog: Why we forked the RevenueCat SDKs](/blog/why-we-forked-the-revenuecat-sdks)
