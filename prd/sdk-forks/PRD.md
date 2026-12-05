# SDK forks and the fork pipeline (scope 1.13)

**The forks are drop-in RevenueCat SDKs that talk to FullRevenue.** Each of the 10 forks keeps RevenueCat's public API and every name that app code imports (`Purchases.configure`, `Purchases.shared`, `import RevenueCat`, `com.revenuecat.purchases.*`, `package:purchases_flutter`), so apps and every RevenueCat guide keep working. What changes is the default API host (`https://up.vocostar.com`), the response-signing key the SDK trusts (ours), the registry names we publish under, and a fork banner in each README. One script re-applies all of this after every upstream merge.

Status and per-repo results: [docs/STATUS.md](../../docs/STATUS.md) row 1.13. Research behind this: `company/docs/research/revenuecat-tech/sdk-surface-and-fork-plan.md` and `sdk-wire-protocol.md` (private repo).

## 1. Names: keep what code imports, rename what a registry owns

**Rule: a name stays when changing it would break app code; a name changes when it is a registry entry RevenueCat owns.** We cannot publish to RevenueCat's CocoaPods pods, Maven group or npm scope, and we do not want to: our builds must be distinguishable from theirs.

| Ecosystem | Published as (ours) | Kept unchanged (what apps import) | Why |
|---|---|---|---|
| iOS, CocoaPods | `RevenueCat`, `RevenueCatUI` | Swift modules `RevenueCat`, `RevenueCatUI` (`s.module_name`) | Pod names are global on trunk; `import RevenueCat` is in every app file |
| iOS, SPM | `https://github.com/RevenueCat/purchases-ios`, tags `<version>-fullrevenue` | package identity `purchases-ios`, products `RevenueCat`, `RevenueCatUI` | SPM identity comes from the URL's last path part, which is the same |
| Android | Maven `com.revenuecat.purchases:purchases`, `purchases-ui`, … (same artifact ids) | Kotlin packages `com.revenuecat.purchases.*` | 935 source files and every app import use the package; the Maven group must be a domain we own |
| Hybrid common | pods `PurchasesHybridCommon(UI)` (modules `PurchasesHybridCommon(UI)`), Maven `com.revenuecat.purchases:purchases-hybrid-common`, npm `@revenuecat/purchases-typescript-internal(-esm)`, `@revenuecat/purchases-js-hybrid-mappings` | module names; TypeScript import specifiers through npm aliases | wrappers import these modules by name |
| React Native | npm `react-native-purchases`, `-ui`, `-store-galaxy` | `import Purchases from "react-native-purchases"` via `"react-native-purchases": "npm:react-native-purchases@<v>"`; local pods `RNPurchases`, `RNPaywalls` | npm aliases give a zero-code swap |
| Flutter | git dependency `github.com/fullappio/purchases-flutter`, tags `<version>-fullrevenue`; a FullRevenue-hosted pub repository later | package names `purchases_flutter`, `purchases_ui_flutter` (`publish_to: none`) | Dart imports use the package name, and pub.dev names are RevenueCat's |
| Web | npm `@revenuecat/purchases-js`, `@fullrevenue/purchases-js-vega` | `"@revenuecat/purchases-js": "npm:@revenuecat/purchases-js@<v>"` keeps imports | npm alias |
| Capacitor | npm `@revenuecat/purchases-capacitor`, `-ui` | install through the alias `@revenuecat/purchases-capacitor`, so Capacitor's generated pod and SPM names (derived from the package name) stay `RevenuecatPurchasesCapacitor` | a direct scoped install would change the generated native names; not supported until verified |
| KMP | Maven `com.revenuecat.purchases:purchases-kmp-*` | Kotlin packages `com.revenuecat.purchases.kmp.*` | same as Android |
| Unity | OpenUPM `com.revenuecat.purchases-unity` (built from tags `upm/<version>`); the UI package installs from git, as upstream | C# namespaces, assembly names | `using RevenueCat;` stays |
| Cordova | npm `cordova-plugin-purchases` | plugin id `cordova-plugin-purchases`, global `Purchases` | config.xml and app code refer to the id and global |

**Versions:** registries get the upstream version number unchanged (npm `@revenuecat/purchases-js@1.67.0` is RevenueCat 1.67.0 plus our patches). Git-resolved ecosystems (SPM, Flutter git deps, the KMP submodule, podspec `:tag`) use tags `<upstream version>-fullrevenue`, because the forks also carry RevenueCat's own tags. Hotfixes between upstream releases: `-fullrevenue.2`.

**Trademark position.** Keeping `RevenueCat` as a Swift module and Kotlin package name is a code-compatibility identifier, not a product name: our products are named FullRevenue, every README and package description says "Fork of RevenueCat's MIT SDK, maintained by FullRevenue, not affiliated with RevenueCat", and we never use RevenueCat's logo. The research doc recommended renaming modules too, with a codemod for apps; we chose compatibility because a rename breaks every app file and every guide. **Counsel should confirm this before the first public release** (open question 1).

## 2. What the patches change

**Hosts.** Every RevenueCat host in shipped code points at `{{apiHost}}` (default `https://up.vocostar.com`): main API, web billing, diagnostics, paywall events, ad events, the fallback host (`api-production.8-lives-cat.io`), the second API source (`api.rc-backup.com`), and purchases-js's API and events hosts. Checkout branding assets go to `{{assetsHost}}` (`https://assets.vocostar.com`). `setProxyURL` still overrides all of them, so self-hosters need no custom build.

**Signing key.** iOS `Signing.publicKey` and Android `DEFAULT_PUBLIC_KEY` carry FullRevenue's Ed25519 root public key (`gXdn2hmqR/TbdtQwK02laE0YgFz0Rtf918LICLrgZhg=`), so Trusted Entitlements verify against our server (section 4).

**Behaviour patches (small, each one closes a proxy-mode leak):**
1. Android: diagnostics, paywall events and ad events honour `proxyURL` (upstream sends them to RevenueCat hosts even behind a proxy).
2. purchases-js: analytics events honour `httpConfig.proxyURL` (upstream sends them to `e.revenue.cat`).
3. Flutter web: `Purchases.setProxyURL` works. Two rules: the web plugin only handled `setProxyURL` while the Dart API sends `setProxyURLString`, and the handler awaited the result of hybrid-mappings' `setProxyUrl` as a promise although it returns `void`, so every call threw (found by the 2026-10-02 release check).
4. purchases-js UI: "Secure checkout by RevenueCat" reads "Secure checkout by FullRevenue" in all 34 locales.

**Packaging.** Registry names (section 1), dependency pins between forks (hybrid-common → our iOS and Android; wrappers → our hybrid-common; hybrid-mappings → our purchases-js through an npm alias; the Flutter UI package → our Flutter core over git; KMP's iOS submodule → our purchases-ios), POM/podspec/package metadata (homepage, repository, author, description with the disclaimer).

**Licensing.** Every upstream `LICENSE` keeps RevenueCat's notice (and JayShortway's for KMP) unchanged; the pipeline adds one line after it: `Copyright (c) 2026 RevenueDot (modifications in this fork)`. Packages that shipped without a notice get one (`typescript/`, `purchases-js-hybrid-mappings/`, `purchases-capacitor-ui/`, and the one-word Galaxy stub). Podspecs point `:file => 'LICENSE'`. Third-party headers (AOSP, FasterXML) are untouched. Google Play SDK Console tokens (`verification.properties`) that belong to RevenueCat's coordinates are removed from KMP.

**Not changed on purpose:** log strings and doc comments that mention RevenueCat, API key prefixes (our server issues the same `appl_`, `goog_`, `rcb_`, `test_` prefixes, so the web SDK's prefix check passes unchanged), class names, `RevenueCatUI` exports.

## 3. The pipeline (`scripts/forks/`)

| File | Job |
|---|---|
| `config.json` | Org, branch names, variables (`apiHost`, `assetsHost`, `signingPublicKey`, `mavenGroup`, `npmScope`, `gitTagSuffix`, disclaimer and banner text), leak patterns, npm name map |
| `rules/<repo>.json` | Per-repo patch spec: ordered rules plus `publishes`, `scanExclude`, `checks`, `version` (where the fork declares its own version) and `pins` (version pins on other forks) |
| `rules/_shared.json` | Rule groups used by several repos: podspec metadata, Gradle POM properties, npm metadata |
| `lib/pins.ts` | Pins between forks: rewrites each pin that follows a fork to that fork's current version, and checks that every pinned version has a fork release branch or tag |
| `lib/rules.ts` | The rule engine. Rule types: `replace` (string or regex, file globs), `json` (JSON Pointer set/remove, `{{current}}`), `rename`, `copy`, `delete`, `license`, `banner`, `submodule`, `include` |
| `apply.ts` | Applies a repo's rules, writes `.fullrevenue/fork.json` (rules hash, upstream merge base, host, key), runs the leak scan and the pin check (`--pins` runs only the pin check), and with `--commit`/`--push` commits one "FullRevenue fork patches" commit on the patch branch |
| `check.ts` | Runs the leak scan, the pin check and a repo's checks on a committed ref in a throwaway worktree (installs never touch the checkout); `lib/unalias.mjs` points unpublished `@fullrevenue/*` aliases at the identical upstream builds for installs |
| `sync-upstream.sh` | Fetch upstream + tags → branch `upstream-sync` from `fullrevenue/main-patches` → merge upstream (conflicts resolved to upstream; the rules regenerate our side) → re-apply rules → pin check (runs even with `--no-checks`) → checks → push branch and new tags → open or update a PR into `fullrevenue/main-patches` |
| `e2e/purchases-js.e2e.ts` | The forked web SDK against the real server (section 5) |

**Every rule is idempotent and loud.** Running the pipeline twice changes nothing the second time. A rule whose target moved upstream fails with "Rule did not match … update the rule" instead of silently skipping, unless it is marked `optional`. After the rules run, the **leak scan** fails the repo if any RevenueCat API host, events host, fallback host, asset CDN or RevenueCat's signing key is left in shipped code (tests, examples, docs and changelogs are excluded per repo).

**Pins between forks come from the forks, not from hard-coded numbers.** Each pin is declared once in `rules/<repo>.json` `pins`, with the fork it names (`dep`), the files, a regex whose group 1 is the version, and `follow`:
- `follow: "fork"`: at apply time the pin is rewritten to the version the dependency fork carries on `fullrevenue/main-patches` (read from its `version` source). Used for hybrid-mappings → purchases-js (now 1.67.0; upstream pinned 1.66.0), wrappers (React Native, Flutter, Capacitor, Unity, Cordova) → hybrid-common (19.4.1), and the packages that pin their own core (Flutter UI → Flutter core, React Native and Capacitor UI packages → their core). A version that is not a plain release (for example `-SNAPSHOT`) or has a different major version is left alone and reported.
- `follow: "upstream"`: upstream's number stays. Used for hybrid-common → iOS and Android and KMP → Android and iOS, because the native patch branches are unreleased `-SNAPSHOT` versions and the dependent was built against that exact upstream release.

**The pin check fails when a pin names a version no fork provides.** Every pinned version must exist in the dependency fork as branch `fullrevenue/release-<v>` or tag `<v>-fullrevenue`; a pin on the same repo must equal its own version. The check follows each release branch and checks its pins too (wrapper → hybrid-common 19.4.1 → Android 10.23.0). It runs in `apply.ts` (reported), `apply.ts --pins` (exit 1), `check.ts` (a failing check) and `sync-upstream.sh` (fails the repo). Its message names the command that creates the missing branch.

Current pins and the release branches they need (all pushed). Releases are tagged `<version>-fullrevenue` on these branches; [docs/STATUS.md](../../docs/STATUS.md) row 1.13 lists what is on each registry.

| Pin | Version | Fork branch |
|---|---|---|
| hybrid-common `main-patches` → iOS, Android, purchases-js | 5.91.0, 10.23.3, 1.67.0 | `purchases-ios` `fullrevenue/release-5.91.0`, `purchases-android` `fullrevenue/release-10.23.3`, `purchases-js` `fullrevenue/release-1.67.0` |
| hybrid-common release 19.4.1 → iOS, Android, purchases-js | 5.91.0, 10.23.0, 1.67.0 | the same iOS and purchases-js branches, `purchases-android` `fullrevenue/release-10.23.0` |
| Wrappers (React Native, Flutter, Capacitor, Unity, Cordova) → hybrid-common | 19.4.1 | `purchases-hybrid-common` `fullrevenue/release-19.4.1` |
| KMP `main-patches` → Android, iOS submodule | 10.22.1, 5.91.0 | `purchases-android` `fullrevenue/release-10.22.1`, `purchases-ios` `fullrevenue/release-5.91.0` |
| KMP release 3.10.1 → Android, iOS submodule | 10.22.1, 5.90.2 | `purchases-android` `fullrevenue/release-10.22.1`, `purchases-ios` `fullrevenue/release-5.90.2` |
| Wrapper releases | React Native 10.10.2, Capacitor 13.6.1, Cordova 8.2.3, Flutter 10.13.2, Unity 9.11.1, KMP 3.10.1 | `fullrevenue/release-<version>` in each fork |

**Branches in each fork:**
- `main`: upstream `main` at fork time plus three README-only commits made by hand before the pipeline existed. The pipeline never pushes to it; nothing is built from it.
- `fullrevenue/main-patches`: `main` (merged in, so GitHub shows `main` only as behind) plus upstream merges plus the pipeline commits. **The GitHub default branch since 2026-10-03**, so the repo page shows the FullRevenue README (the `readme` rule) instead of RevenueCat's. This is what we build and publish from. Why not patch `main`: `scripts/forks/README.md`.
- `upstream-sync`: created by `sync-upstream.sh`; merges into `fullrevenue/main-patches` by PR.
- `fullrevenue/release-<upstream tag>`: an upstream release tag plus the pipeline commit, made with `apply.ts --base <tag> --branch fullrevenue/release-<tag>`. Release tags `<tag>-fullrevenue` are cut from these. Which ones exist follows from the pins (table above).

**Self-host builds:** `apply.ts --var apiHost=https://iap.example.com --var signingPublicKey=<your key>` (or `FULLREVENUE_FORK_API_HOST` / `FULLREVENUE_FORK_SIGNING_PUBLIC_KEY`) produces forks for another host and key.

**Commands:**
```
pnpm tsx scripts/forks/apply.ts --all --commit --push     # (re)patch every fork on fullrevenue/main-patches
pnpm tsx scripts/forks/apply.ts --all --pins              # pin check only
pnpm tsx scripts/forks/apply.ts --repo purchases-android --base 10.23.3 --branch fullrevenue/release-10.23.3 --push   # a release branch a pin needs
pnpm tsx scripts/forks/check.ts --all --clean             # run every fork's checks
scripts/forks/sync-upstream.sh --all                      # after upstream releases
pnpm tsx scripts/forks/e2e/purchases-js.e2e.ts            # web SDK against the real server
```

## 4. Response signing (Trusted Entitlements)

**The server signs every 2xx/3xx response under `/v1` and `/rcbilling` exactly as RevenueCat's SDKs verify, so apps on our forks get `VERIFIED` entitlements instead of `FAILED`.**
- Code: `apps/server/src/services/signing.ts` (WebCrypto only, runs on Node and Workers), mounted in `apps/server/src/app.ts`.
- Key: `FULLREVENUE_SIGNING_KEY` = base64 of the 32-byte Ed25519 root seed. `pnpm tsx scripts/signing-keygen.ts` makes one. No key → no signing, and the SDK's default informational mode reports `FAILED` without blocking access.
- Wire format: 180-byte `X-Signature` (intermediate key, expiry in days, root signature, salt, payload signature); the payload covers salt, API key, `X-Nonce`, raw request path, `X-Post-Params-Hash`, `X-Headers-Hash`, `X-RevenueCat-Request-Time`, `X-RevenueCat-ETag` and the body. The server mints a 30-day intermediate key in memory and renews it with 7 days left.
- Public key: `GET /.well-known/fullrevenue-signing-key` returns `{ algorithm: "Ed25519", public_key, … }`; the same value is `signingPublicKey` in `config.json` and is baked into the iOS and Android forks.
- Contract tests (`apps/server/test/signing.test.ts`): an independent verifier accepts all 8 real RevenueCat production signatures published in purchases-ios `SigningTests.swift` (proving the byte layout matches the SDKs), then accepts our server's signatures for iOS- and Android-shaped requests and rejects tampered body, nonce, path, API key, request time, wrong root key and an expired intermediate key.
- **Key custody:** the production root seed is held in two places only: the team's password manager and the `FULLREVENUE_SIGNING_KEY` secret of the `fullrevenue` Worker behind `up.vocostar.com`. No copy is kept on disk and it is never committed. The public key `gXdn2hmqR/TbdtQwK02laE0YgFz0Rtf918LICLrgZhg=` is published at https://up.vocostar.com/.well-known/fullrevenue-signing-key. Rotating it means re-running the pipeline with the new public key and shipping new SDK builds, so rotation is rare; a future step is to keep the root offline and give the server only pre-signed intermediate keys.
- Self-hosters on our official builds cannot sign with our root key. They either leave verification at the default (`DISABLED` on React Native, Flutter, KMP and TypeScript; informational elsewhere) or build forks with their own key (section 3).

## 5. Verification

- **Leak scan:** clean on all 10 forks.
- **Idempotency:** a second `apply.ts --all` run changes nothing, on `fullrevenue/main-patches` and on every release branch.
- **Pin check:** passes on all 10 forks; a pin moved to a version with no fork branch (tested with hybrid-common 19.9.9 in Cordova) fails with the command that creates the branch.
- **README banners:** no fork README says "pre-alpha"; the banner says the fork is published and gives its install line.
- **Web SDK end to end** (`e2e/purchases-js.e2e.ts`): the built fork bundle defaults to `https://up.vocostar.com` with no RevenueCat host; against the real server (own process, in-memory PGlite, production signing key) it configures with `proxyURL`, reads customer info, reads offerings, buys through the Test Store modal, sees the `pro` entitlement active, and the server's state agrees. Every SDK call, including analytics events, went to the proxy URL, and a nonce-signed response verified with the key baked into the forks.
- Per-repo checks and what is skipped for missing toolchains: [docs/STATUS.md](../../docs/STATUS.md).

## 6. Not done yet, and what each needs

1. **Counsel sign-off** on keeping `RevenueCat` module/package identifiers (section 1) and on the copyright line naming "FullRevenue" rather than Circo, Inc.
2. **npm trusted publishing:** npm accepts a trusted publisher only on a package that exists, so each new `@fullrevenue` package needs one manual publish with Kai's 2FA (done for all ten on 2026-10-02), then `npm trust github <package> --repo fullrevenue/<repo> --file fullrevenue-release.yml --env production`. After that the fork's `fullrevenue-release.yml` publishes on every `<version>-fullrevenue` tag. Dry runs of that workflow upload the exact tarballs of packages not on npm yet (artifact `npm-tarballs`). CocoaPods trunk, Maven Central (`release-maven.yml` here, or each Android-based fork's own workflow) and the OpenUPM listing (in review) are set up.
3. **Release order:** iOS, Android → hybrid-common → purchases-js → hybrid-mappings → wrappers. Flutter's vendored `assets/web/purchases_js_hybrid_mappings.js` is replaced at release time by `dist/index.umd.js` from `@revenuecat/purchases-js-hybrid-mappings` of the pinned hybrid-common version (the same file upstream's fastlane downloads from its own package); the string-patch rules stay as a fallback and count as applied when the file already carries our host.
4. **CI:** a daily GitHub Actions job in this repo running `sync-upstream.sh --all`, with JDK 17 + Android SDK (Android, KMP), Xcode (iOS `swift build`/tests), Flutter, and Unity where licensable.
5. **Infrastructure:** `up.vocostar.com` is live with `FULLREVENUE_SIGNING_KEY` (done 2026-09-30); `assets.vocostar.com` serving checkout branding assets is not set up.
6. **Paywall renderer for web:** fork `@revenuecat/purchases-ui-js` from its npm tarball (its source repo is private) so purchases-js stops pulling RevenueCat's package at build time.

## 7. FullRevenue Flutter fork: decision 3, not published (2026-12-04)

**Question.** FullRevenue (`prd/fullrevenue/PRD.md`, phase 3) has no CocoaPods or Maven publishing account yet. Could `fullappio/purchases-flutter` be a Dart-level fork of RevenueCat's latest Flutter release (12.1.0) that keeps the stock native SDKs from the official registries and only makes `configure` use `https://up.vocostar.com` as the proxy by default? That is safe only if the stock natives send **every** request to `proxyURL`.

**Versions checked** (what 12.1.0 pins): `ios/purchases_flutter.podspec` and `android/build.gradle` pin purchases-hybrid-common **21.3.0**, which pins purchases-ios **5.106.0** (`PurchasesHybridCommon.podspec:18`), purchases-android **11.5.0** (`android/gradle/libs.versions.toml:11`) and purchases-js **1.79.0** (`purchases-js-hybrid-mappings/package.json:33`; the Flutter package vendors that bundle as `assets/web/purchases_js_hybrid_mappings.js`).

**iOS 5.106.0: yes, everything goes to the proxy.**
- `Sources/Networking/HTTPClient/HTTPRequestPath.swift:194-213`: `url(proxyURL:…)` returns the proxy base first, before any per-path host, API source or fallback index. The paths with their own hosts (remote-config fallback `api-production.8-lives-cat.io`, diagnostics `api-diagnostics.revenuecat.com`, feature/paywall events `api-paywalls.revenuecat.com`, ad events `a.revenue.cat`; lines 226-235, used at 280-308) go through the same function, so they are proxied too.
- `Sources/Networking/HTTPClient/HTTPClient.swift:901-905`: every request is built with `SystemInfo.proxyURL`. `HTTPClient.swift:404-408`: no fallback host when a proxy is set.
- `Sources/Networking/APISourceFailover.swift:66-74`: the new API sources (`api.revenuecat.com`, `api.rc-backup.com`, `RemoteConfigSourceProvider.swift:109-112`) and their health checks apply only when `SystemInfo.proxyURL == nil`. Remote-config blob sources have no built-in default (`RemoteConfigSourceProvider.swift:262-263`); they come from the config the proxy serves.
- Paywall images, fonts and web bundles load from URLs in server responses, so our server decides them.

**Android 11.5.0: no. Three kinds of request skip `proxyURL` and still reach RevenueCat.**
- `purchases/src/main/kotlin/com/revenuecat/purchases/common/AppConfig.kt:34-37` hard-codes the hosts. Lines 58-65 apply `proxyURL` only to `baseURL` and drop the fallback list.
- **Diagnostics:** `common/Backend.kt:610-626` posts to `AppConfig.diagnosticsURL` (`https://api-diagnostics.revenuecat.com/`). They are collected even without `diagnosticsEnabled`: remote `sdk_settings` turns them on (`PurchasesFactory.kt:217-231`).
- **Paywall, Customer Center and workflow feature events:** `PurchasesFactory.kt:588` builds the events manager on `AppConfig.paywallEventsURL` (`https://api-paywalls.revenuecat.com/`), and `Backend.kt:664-690` posts to it. RevenueCatUI paywalls and Customer Center, the core checkpoint-workflow resolver (`PurchasesOrchestrator.kt:231`) and the Dart API `Purchases.trackCustomPaywallImpression` (`lib/purchases_flutter.dart:1513` → hybrid-common `common.kt:1488`) feed it.
- **Ad events:** `PurchasesFactory.kt:597` uses `AppConfig.adEventsURL` (`https://a.revenue.cat/`), fed by the Dart ad-tracking API (`lib/purchases_flutter.dart:1743-1772` → hybrid-common `common.kt:1239-1465`).
- `common/HTTPClient.kt:445` builds the URL from the `baseURL` it receives and does not substitute the proxy. RevenueCat's `main` on 2026-12-04 (after 11.7.0) has the same lines, so a newer hybrid-common does not fix this yet. RevenueDot's Android rule (`rules/purchases-android.json`, the `diagnosticsBaseURL`/`paywallEventsBaseURL`/`adEventsBaseURL` patch) closes exactly these three leaks. Its anchors (`AppConfig.kt:57`, `PurchasesFactory.kt:588/597`, `Backend.kt:621`) still exist at 11.5.0.

**purchases-js 1.79.0 (Flutter web): no in the stock bundle, but the vendored bundle can be fixed without a native fork.** `src/networking/http-client.ts:46` uses `proxyURL`. `src/behavioural-events/events-tracker.ts:83` sends analytics to `httpConfig.eventsURL ?? https://e.revenue.cat`, and the hybrid mappings pass only `proxyURL` (`purchases-common.ts:72-74`). Checkout branding assets come from `https://da08ctfrofx1b.cloudfront.net` (`src/networking/assets.ts:2`, `.env.production`). The paywall renderer (`@revenuecat/purchases-ui-js` 4.20.1) loads `rc-host.iife.js` for `web_view` components from `https://sdk.revenuecat-static.com`. All of these are string-patchable in `assets/web/purchases_js_hybrid_mappings.js`. Add `revenuecat-static\.com` to `leakPatterns`. The FullRevenue Rust server already serves `POST /v1/events` and `/rcbilling/v1/branding` (`crates/rd-api/src/sdk_rest.rs:106-117`).

**Decision: 3. No Dart-level fork on stock natives is published.** An app using paywalls, Customer Center, ad tracking or custom paywall impressions, or receiving diagnostics enabled by remote config, would send requests from Android to RevenueCat. `fullappio/purchases-flutter` stays at its "Initial commit". The pipeline was not run for FullRevenue, and `scripts/forks` was not renamed. A local clone of upstream 12.1.0 (remotes `upstream`, `origin` = fullappio, `revenuedot`) is at `~/.t3/projects/purchases-flutter`.

**What it takes to ship without leaks (pick one):**
1. **Android native fork chain (recommended).** Fork `purchases-android` 11.5.0 with the existing proxy patch plus host and signing-key rules, and fork `purchases-hybrid-common` 21.3.0's Android module to depend on it. Publish both to a Maven repository FullRevenue controls, under a group on a domain it owns. Then publish the Flutter fork with `android/build.gradle` pointing at that group. iOS can stay stock: it does not leak. For publishing, the Flutter plugin already adds repositories to the app (`android/build.gradle:16-21`, `rootProject.allprojects`), so any of these works without app changes (unless an app sets `FAIL_ON_PROJECT_REPOS`):
   - Maven Central: needs a Central Portal account, DNS verification of the namespace and a GPG key.
   - JitPack, built from `fullappio` tags: no account, but a multi-module JDK 17 build is not verified there.
   - A static Maven repository on FullRevenue's Cloudflare (R2 or the Worker).

   Trusted Entitlements (FullRevenue key `BV5ZcomVqOAyW2IczQw/M3JI7zs9tvMb5vKiY1f6uWE=`) need the iOS fork chain too: purchases-ios, hybrid-common iOS, pods on trunk. Until then signature verification stays at Flutter's default (disabled).
2. **Reuse RevenueDot's published natives.** Flutter 10.13.2-revenuedot → hybrid-common 19.4.1 → Android 10.23.0 and iOS 5.91.0 are on Maven Central (`app.revenuedot.purchases`) and CocoaPods trunk (`RevenueDotPurchasesHybridCommon`), with the proxy patch. A FullRevenue Dart layer on top only needs the default proxy `https://up.vocostar.com`. Costs: two major versions behind 12.1.0, RevenueDot's signing key baked in (verification must stay off), and FullRevenue depends on RevenueDot's registry entries.
3. **Upstream fix.** If RevenueCat makes Android diagnostics and events honour `proxyURL`, as iOS already does, the Dart-level plan becomes valid as written. Re-check `AppConfig.kt` at every hybrid-common bump (AGENTS.md upstream watch).

**Rules that changed upstream (for whoever runs the pipeline on 12.x):** both Flutter web `setProxyURL` behaviour patches (section 2, item 3) are upstream since at least 12.1.0 (`lib/web/purchases_flutter_web.dart:133` handles `setProxyURLString`; line 331 calls `setProxyUrl` without awaiting). Those two rules no longer match and should be removed, not marked optional. The podspec, Gradle and `Package.swift` pins move from 19.4.1 to 21.3.0.

## 8. FullRevenue SDK chain: Android natives on our own Maven (R2), Flutter 12.1.0 (2026-12-04)

**Decision taken (section 7, option 1):** fork purchases-android 11.5.0 and the Android part of purchases-hybrid-common 21.3.0, publish them to a static Maven repository on Cloudflare R2 in the FullApp account, and build the Flutter fork on top. iOS stays on RevenueCat's stock pods (5.106.0 through hybrid-common 21.3.0), which send every request to `proxyURL` (section 7). Flutter web is fixed in the vendored purchases-js bundle.

**Pipeline (`scripts/forks`) for FullRevenue.** `config.json`: org `fullappio`, branches `fullrevenue/main-patches` and `fullrevenue/release-<v>`, host `https://up.vocostar.com`, key `BV5ZcomVqOAyW2IczQw/M3JI7zs9tvMb5vKiY1f6uWE=`, Maven group `io.fullapp.fullrevenue`, repository `https://maven.fullapp.io` (bucket `fullrevenue-maven`), tag suffix `-fullrevenue`, FullRevenue copyright line and disclaimer, `revenuecat-static\.com` added to the leak patterns. Brand names, README markers (`<!-- fullrevenue:readme:start -->`), the stamp folder (`.fullrevenue/fork.json`) and the release-branch prefix come from config instead of being hard-coded. New: `platforms` (`["android", "web"]`; rules, pins and checks marked `"platform": "ios"` or `"npm"` are skipped and their `platformPaths` leave the leak scan), the `write` rule type, the `signingNote` README field, and `publish-maven.ts` + `maven/static-repo.init.gradle` (scripts/forks/README.md, "Static Maven repository on Cloudflare R2"). The scripts run on Node 24 without an install. The rules of the seven other forks were renamed only; they are not re-verified against current upstreams.

**What was built and published.**

| Fork | Source (github.com/fullappio) | Tag / build commit | Published |
|---|---|---|---|
| purchases-android 11.5.0 | `purchases-android`, default branch `fullrevenue/main-patches` | `11.5.0-fullrevenue` = `e118ae1a6` | `io.fullapp.fullrevenue:purchases`, `purchases-ui`, `purchases-store-amazon`, `purchases-store-galaxy`, `purchases-bom`, `purchases-debug-view-noop`, `purchases-admob`, `purchases-admob-next-gen`, `purchases-codegen-plugin` (+ plugin marker `io.fullapp.fullrevenue.codegen`), version `11.5.0-fullrevenue` |
| purchases-hybrid-common 21.3.0 (Android) | `purchases-hybrid-common` | `21.3.0-fullrevenue` = `617c2e39` | `io.fullapp.fullrevenue:purchases-hybrid-common`, `-ui`, `-store-galaxy`, version `21.3.0-fullrevenue`, depending on `io.fullapp.fullrevenue:purchases*:11.5.0-fullrevenue` |
| purchases_flutter 12.1.0 | `purchases-flutter` (the "Initial commit" history was replaced) | `12.1.0-fullrevenue` = `54a5e0d4` | git dependency; packages `purchases_flutter`, `purchases_ui_flutter` (path), `purchases_admob_flutter` (path) |

The release branches carry one more commit after the Android build commits that only refreshes `.fullrevenue/fork.json`. Releases: https://github.com/fullappio/purchases-android/releases/tag/11.5.0-fullrevenue, https://github.com/fullappio/purchases-hybrid-common/releases/tag/21.3.0-fullrevenue, https://github.com/fullappio/purchases-flutter/releases/tag/12.1.0-fullrevenue. Each repo's `main` is the upstream release commit, so `main...fullrevenue/main-patches` shows exactly FullRevenue's changes.

**Patches.** Android: every built-in host → `https://up.vocostar.com`; diagnostics, paywall/Customer Center events and ad events follow `proxyURL` (the three leaks of section 7); FullRevenue's signing key. Hybrid-common: group and `purchases = "11.5.0-fullrevenue"` in `libs.versions.toml`, `https://maven.fullapp.io` in `settings.gradle.kts`. Flutter: `configure` sends `setProxyURLString(https://up.vocostar.com)` first unless the app called `setProxyURL` (explicit wins; `Purchases.defaultProxyURL`; tests in `test/fullrevenue_default_proxy_test.dart`); `android/build.gradle` and the UI plugin add `maven { url 'https://maven.fullapp.io'; content { includeGroup 'io.fullapp.fullrevenue' } }` and depend on `io.fullapp.fullrevenue:purchases-hybrid-common(-ui):21.3.0-fullrevenue`; web bundle: events go to `httpConfig.proxyURL` else the host, CloudFront branding assets and `sdk.revenuecat-static.com` (paywall `web_view` host script `rc-host.iife.js`) → `https://up.vocostar.com`, which does not serve that script yet, so `web_view` paywall components do not load on web; the two upstreamed `setProxyURL` web rules are removed; iOS podspec/SPM rules are kept with `platform: ios` (off). Signature verification stays at Flutter's default (disabled).

**Verification (2026-12-04).**
- purchases-android: `:purchases:testDefaultsReleaseUnitTest` 6,944 tests, 0 failures, 10 skipped (JDK 21: 11.5.0's Paparazzi plugin needs it).
- hybrid-common: `:hybridcommon:testReleaseUnitTest` 242 and `:hybridcommon-ui:testReleaseUnitTest` 68 tests, 0 failures, resolving `io.fullapp.fullrevenue:purchases:11.5.0-fullrevenue` from `https://maven.fullapp.io`.
- Flutter (Flutter 3.44.2, upstream's pin in `mise.toml`): `flutter analyze lib test` 0 errors (under Flutter 3.50.1 the warning and info counts, 33 and 59, equal unpatched 12.1.0's); `flutter test` 217 (`purchases_flutter`, 3 of them for the default proxy), 79 (`purchases_ui_flutter`), 12 (`purchases_admob_flutter`), all pass. `check.ts` on `fullrevenue/main-patches`: leak scan, pins (Flutter → hybrid-common 21.3.0 → Android 11.5.0), README, checks all pass.
- Leak scan clean on all three source trees and on the bytecode of every published AAR/JAR and of the built APKs (`api.`/`api-diagnostics.`/`api-paywalls.revenuecat.com`, `a.`/`e.revenue.cat`, `8-lives-cat.io`, `rc-backup.com`, the CloudFront CDN, `revenuecat-static.com`, RevenueCat's key).
- `publish-maven.ts` refused any POM or module file depending on `com.revenuecat.purchases`; `curl -I https://maven.fullapp.io/io/fullapp/fullrevenue/purchases/11.5.0-fullrevenue/purchases-11.5.0-fullrevenue.pom` → 200 `application/xml`, and the AAR's SHA-1 matches its `.sha1`.
- A new Flutter app with the README's git install lines (`ref: 12.1.0-fullrevenue`) builds a debug APK; its `debugRuntimeClasspath` holds `io.fullapp.fullrevenue:purchases-hybrid-common(-ui):21.3.0-fullrevenue`, `purchases`, `purchases-ui`, `purchases-store-amazon:11.5.0-fullrevenue` and no `com.revenuecat.purchases` artifact; the APK's DEX carries FullRevenue's key and the proxy patch. `revenuecat_examples/purchase_tester` builds the same way. (`api_tester` lists the plugins as dev dependencies, which Flutter leaves out of app builds, so it proves nothing about Gradle.)
- Not done: an end-to-end purchase against up.mabza.dev (later phase; the Worker is not deployed).

**Republishing on the next upstream release** (for example hybrid-common 21.4.0 pinning Android 11.6.0, Flutter 12.2.0):
1. In each fork checkout: `git fetch upstream --tags`. Re-check section 7's leak list in the new Android `AppConfig.kt`, `PurchasesFactory.kt`, `Backend.kt`.
2. `node scripts/forks/apply.ts --repo purchases-android --base <v> --branch fullrevenue/release-<v> --commit`; fix any rule that "did not match"; run the unit tests; `node scripts/forks/publish-maven.ts --repo purchases-android` (JDK 21, `ANDROID_HOME`, wrangler logged in to the FullApp account; `WRANGLER=<path>` picks the binary); tag `<v>-fullrevenue` at the published commit and push branch, tag, upstream tag; move `fullrevenue/main-patches`; GitHub release.
3. The same for purchases-hybrid-common (its tests resolve the new Android version from the repository, so publish Android first), then `apply.ts --repo purchases-flutter --base <v> --branch fullrevenue/release-<v> --commit` (the hybrid-common pin follows the hybrid-common fork's version), `check.ts --repo purchases-flutter --ref fullrevenue/release-<v>`, a debug APK of `revenuecat_examples/purchase_tester`, push, tag, release.
4. Maven releases are immutable: `publish-maven.ts` refuses a version whose POM is online; a fix ships as `<v>-fullrevenue.2` style versions only after `config.json`/the script learn that suffix.

**Adding the iOS chain later** (needed for Trusted Entitlements on iOS): fork purchases-ios at the version hybrid-common pins (5.106.0 for 21.3.0) with `rules/purchases-ios.json`, publish its pods (CocoaPods trunk needs an account, or a private spec repo / SPM tags on fullappio), add `"ios"` to `config.json` `platforms` so the hybrid-common and Flutter podspec/SPM rules and pins run, publish `FullRevenuePurchasesHybridCommon(UI)`, re-release Flutter, and only then document `EntitlementVerificationMode.informational`/`enforced` for FullRevenue apps.

**Moved (2026-12-04, owner's decision):** the Maven repository is `https://maven.fullapp.io`, R2 bucket `fullrevenue-maven` in the **FullApp** Cloudflare account (zone `fullapp.io`). The 370 published files were copied unchanged (checksums verified) and the Vocostar bucket and `maven.vocostar.com` were deleted. The Flutter fork's Gradle files, the hybrid-common and Android READMEs and the three release notes name the new host; the tag `12.1.0-fullrevenue` was moved to that commit. The Maven group was then renamed `io.fullapp.fullrevenue` (owner, 2026-12-04): the three forks were re-applied from the upstream tags with the new group, purchases-android and hybrid-common rebuilt and republished, and the tags `11.5.0-fullrevenue`, `21.3.0-fullrevenue`, `12.1.0-fullrevenue` moved to those commits. The old `com/vocostar/fullrevenue` files were removed from the repository.
