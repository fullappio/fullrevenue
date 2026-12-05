# fr-email-spike — spike S3: Cloudflare Email Sending from a Rust Worker

`prd/rust-migration/PRD.md` §4, spike S3: prove that a Rust Worker can send mail through the
Cloudflare `send_email` binding with a structured message, text + HTML and an attachment, and that
the failure paths answer cleanly.

It is a **standalone Workers entrypoint** (`#[event(fetch)]` on `worker::Request`/`worker::Response`,
no axum, no `http` feature). The axum adapter in `fr-api-worker` was blocked by a non-`Send` future;
this crate shows the binding needs none of that: `worker` 0.9 with `default-features = false` is
enough.

Nothing here is deployed. `wrangler.toml` has no account id, no route, no sender domain and no
secret; `wrangler dev` simulates the binding and writes the messages to disk.

## Routes

| Route | What it sends |
|---|---|
| `GET /send` | The **structured builder** (`SendEmailBuilder`): from, to, subject, text, html, `Reply-To` and one attachment. This is the shape `apps/server/src/mail/index.ts` sends through in TypeScript today, and the one `fr-mail` should use on Cloud. |
| `GET /send-raw` | A hand-built MIME document through the legacy `EmailMessage` API: `multipart/mixed` containing a `multipart/alternative` body and one attachment. |
| `GET /health` | `{"ok":true}` |
| `GET /` | The route list as text. |

Both send routes answer `{ "ok": true, "message_id": "..." }`. A missing binding or a refused send
answers **503** with JSON.

## Commands

From this directory (`crates/fr-email-spike`):

```bash
# wasm compile gate
CARGO_TARGET_DIR=/tmp/opencode/rd-target-email cargo check -p fr-email-spike --target wasm32-unknown-unknown

# lint and format gates (repository-root or here, both work)
cargo fmt -p fr-email-spike -- --check
CARGO_TARGET_DIR=/tmp/opencode/rd-target-email cargo clippy -p fr-email-spike --target wasm32-unknown-unknown -- -D warnings

# the native test (base64 attachment payload, RFC 4648 vectors)
CARGO_TARGET_DIR=/tmp/opencode/rd-target-email cargo test -p fr-email-spike --lib

# release Worker bundle: writes build/worker/shim.mjs + build/index_bg.wasm
CARGO_TARGET_DIR=/tmp/opencode/rd-target-email worker-build --release

# run it locally: the binding is simulated, emails are written to .wrangler/tmp/email/
CARGO_TARGET_DIR=/tmp/opencode/rd-target-email wrangler dev   # port 8799, see [dev] in wrangler.toml

curl -sS -i http://127.0.0.1:8799/send
curl -sS -i http://127.0.0.1:8799/send-raw
```

`wrangler dev` runs the `[build] command = "worker-build --release"` by itself, so the last two
commands are enough after a checkout. Tool versions used for the evidence below: `wrangler`
4.169.1, `worker-build` 0.9.0, `wasm-bindgen` 0.2.130, Rust 1.95.

Do not add `remote = true` to the binding and do not deploy this Worker: that would send real email
through a real account.

## Evidence (2026-11-30)

### `GET /send` — structured builder

```
HTTP/1.1 200 OK
Content-Type: application/json

{"attachment":"proof.txt","from":"no-reply@example.com","html":true,"message_id":"<Kky8DqYqamVCPGNnpr4b0inBsGjx602hEOpo@example.com>","ok":true,"route":"structured","subject":"FullRevenue spike S3: Email Sending from a Rust Worker","text":true,"to":"test@example.com"}
```

Wrangler wrote the parts and logged them:

```
[wrangler:info] send_email binding called with MessageBuilder:
From: no-reply@example.com
To: test@example.com
Subject: FullRevenue spike S3: Email Sending from a Rust Worker

Text: …/.wrangler/tmp/email/miniflare-a352b6131c1fb53af0a11a5ac484ec41/email-text/Kky8DqYqamVCPGNnpr4b0inBsGjx602hEOpo@example.com.txt
HTML: …/.wrangler/tmp/email/miniflare-a352b6131c1fb53af0a11a5ac484ec41/email-html/Kky8DqYqamVCPGNnpr4b0inBsGjx602hEOpo@example.com.html
Attachment (attachment): proof.txt -> …/.wrangler/tmp/email/miniflare-a352b6131c1fb53af0a11a5ac484ec41/email-attachment/Kky8DqYqamVCPGNnpr4b0inBsGjx602hEOpo@example.com-1.txt
```

The attachment file holds the base64 payload, which decodes back to the source text:

```
$ cat …/email-attachment/Kky8DqYqamVCPGNnpr4b0inBsGjx602hEOpo@example.com-1.txt
VGhpcyBhdHRhY2htZW50IHdhcyBzZW50IGJ5IHJkLWVtYWlsLXNwaWtlIHRocm91Z2ggdGhlIENsb3VkZmxhcmUgc2VuZF9lbWFpbCBiaW5kaW5nLgo=
$ base64 -d … | …
This attachment was sent by fr-email-spike through the Cloudflare send_email binding.
```

The structured path produces **no `.eml`** locally: Miniflare writes `.txt`, `.html` and the
attachment files for a builder message, and only writes an `.eml` for a raw `EmailMessage`. That is
why this crate also has `/send-raw`.

### `GET /send-raw` — MIME multipart

```
HTTP/1.1 200 OK
Content-Type: application/json

{"attachment":"proof.txt","bytes":1303,"from":"no-reply@example.com","message_id":"<wOE3FvSs22FaDa42ABWzX1glHI1SRzWX69Uh@example.com>","ok":true,"route":"raw-mime","subject":"FullRevenue spike S3: Email Sending from a Rust Worker","to":"test@example.com"}
```

```
[wrangler:info] send_email binding called with the following message:
Email: …/.wrangler/tmp/email/miniflare-a352b6131c1fb53af0a11a5ac484ec41/email/wOE3FvSs22FaDa42ABWzX1glHI1SRzWX69Uh@example.com.eml
```

The `.eml` is a real nested multipart document, written back after the binding parsed it:

```
Content-Type: multipart/mixed; boundary="fr-spike-s3-mixed"

--fr-spike-s3-mixed
Content-Type: multipart/alternative; boundary="fr-spike-s3-alternative"

--fr-spike-s3-alternative
Content-Type: text/plain; charset=utf-8
...
--fr-spike-s3-alternative
Content-Type: text/html; charset=utf-8
...
--fr-spike-s3-alternative--

--fr-spike-s3-mixed
Content-Type: text/plain; charset=utf-8; name="proof.txt"
Content-Disposition: attachment; filename="proof.txt"
Content-Transfer-Encoding: 7bit
...
--fr-spike-s3-mixed--
```

(`…` above is `crates/fr-email-spike`; the run used `.wrangler/tmp/email/miniflare-a352b6131c1fb53af0a11a5ac484ec41/`,
a directory Miniflare names per `wrangler dev` session, so the exact hash changes on every run.)

### Failure paths

With `allowed_sender_addresses = ["someone@else.com"]` on the binding (a temporary config, deleted
after the run), the send is refused:

```
HTTP/1.1 503 Service Unavailable
{"error":"send_failed","message":"Error: email from no-reply@example.com not allowed","ok":false,"route":"structured"}
```

With no `[[send_email]]` binding at all:

```
HTTP/1.1 503 Service Unavailable
{"binding":"EMAIL","error":"missing_binding","message":"Binding `EMAIL` is undefined.","ok":false}
```

Both come from `env.send_email("EMAIL")` / `send()` returning an error, never from a panic: the
Worker stays up and answers JSON.

### Size

```
$ ls -l build/index_bg.wasm build/index.js build/worker/shim.mjs
160797  build/index_bg.wasm
 23128  build/index.js
   164  build/worker/shim.mjs
$ gzip -c build/index_bg.wasm | wc -c
62619
```

161 KB of wasm, **63 KB gzipped**, for the whole `worker` runtime plus `serde_json`. `fr-mail` will
add templates, not runtime weight.

## What this proves, and what it does not

Proved:

- `worker` 0.9's `Env::send_email`, `SendEmail` and `SendEmailBuilder` work on wasm32 with
  `default-features = false`, no `http` feature, no axum, no `nodejs_compat`, no Node built-ins.
- The structured shape the TypeScript mailer uses today (`to`, `from`, `subject`, `text`, `html`,
  `replyTo`, `attachments`) maps 1:1 onto `SendEmailBuilder`; `messageId` comes back through
  `EmailSendResult::message_id()`.
- A refused binding and a missing binding can both be turned into a 503 JSON, which is what a mail
  driver needs to keep sign-up and the tick alive.
- MIME `multipart/mixed` with a nested `multipart/alternative` and an attachment is accepted by the
  legacy `EmailMessage` path; the binding re-emits it as a valid `.eml`.

Not proved here (gaps to close before `fr-mail` ships):

1. **Real delivery, senders and DKIM.** The whole run is the local simulator: nothing left the
   machine, no sender domain was onboarded and no signature was checked. DKIM is generated and
   rotated by Cloudflare for the onboarded **sending domain** (`cf-bounce._domainkey.<domain>`),
   with SPF on `cf-bounce.<domain>` and DMARC on `_dmarc.<domain>`; the sender address must be on that
   domain and, on the Workers Free plan, recipients must be verified destination addresses. Proving
   DKIM (`DKIM-Signature`, `Authentication-Results` at the receiver) needs a real account and a real
   inbox — the PRD's S3 exit criterion is **not** met by this run.
2. **Verified sender enforcement cannot be observed locally unless configured.** Miniflare only
   rejects senders when `allowed_sender_addresses` is set on the binding; it has no notion of an
   onboarded domain. The refusal text above is the simulator's, not the production error code
   (`E_SENDER_NOT_VERIFIED`, `E_SENDER_DOMAIN_NOT_AVAILABLE`, …), which only appears on a real send.
3. **Attachment encoding.** The documented `attachments[].content` is a base64 string or binary
   content; the crate encodes the text payload as base64 to match production. The local simulator
   writes that string verbatim (no decoding), so the local proof shows the *payload that would be
   sent*, not the decoded attachment a recipient gets. Binary content (`ArrayBuffer`/typed array)
   **cannot be serialised by `wrangler dev`** (`Cannot serialize value: [object ArrayBuffer]`, a
   documented local limitation); binary attachments can only be tested against a deployed Worker.
   Workers-rs 0.9 exposes the string setter and the typed-array setters, so the type surface is
   there; the production round trip is unverified.
4. **Limits that `fr-mail` must enforce itself.** 25 MiB total message size including attachments,
   32 attachments, 50 recipients combined across to/cc/bcc, 998-character subject, 16 KB of custom
   headers. The binding refuses over-limit messages with `E_*` codes; nothing in this spike exercises
   them.
5. **`strip = true` warning.** The workspace release profile strips symbols, so `wasm-bindgen` warns
   that the `target_features` custom section is missing and it cannot detect enabled Wasm features.
   The build and this Worker work, but the PRD's wasm pipeline should drop `strip = true` and run
   `wasm-opt` on the wasm-bindgen output instead before the API Worker ships (same note as
   `crates/fr-api-worker/README.md`).
6. **Compatibility date.** `compatibility_date = "2025-09-01"` runs locally. Whether production Email
   Service needs a newer minimum is untested; set it to the current date when the real Worker lands.