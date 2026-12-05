# SDK fork pipeline

Applies FullRevenue's patches to RevenueCat SDK forks (`prd/sdk-forks/PRD.md`): API host, response-signing key, registry names, licence lines, the README, behaviour patches that close proxy leaks, and the version pins between forks. Everything is a rule in `rules/<repo>.json` (shared groups in `rules/_shared.json`, variables in `config.json`), run by `apply.ts`, verified by `check.ts`, published by `publish-maven.ts` (Android) and re-applied after every upstream merge by `sync-upstream.sh`.

The scripts run on Node 24 directly (type stripping), no install needed:

```
node scripts/forks/apply.ts --repo purchases-android --base 11.5.0 --branch fullrevenue/release-11.5.0 --commit   # patch an upstream release
node scripts/forks/apply.ts --all --pins              # pin check only
node scripts/forks/apply.ts --all --scan              # leak scan only
node scripts/forks/check.ts --repo purchases-flutter --ref fullrevenue/release-12.1.0 --clean   # leak scan, pins, README, the fork's checks
node scripts/forks/publish-maven.ts --repo purchases-android   # build and upload to https://maven.fullapp.io (R2)
scripts/forks/sync-upstream.sh purchases-flutter      # merge upstream main, re-apply, open a PR
```

Forks are checked out next to this repository (`<parent>/<repo>`, `--workspace` to change it), with remotes `upstream` (RevenueCat) and `origin` (`github.com/fullappio/<repo>`).

## Configuration (`config.json`)

| Key | FullRevenue value | Used for |
|---|---|---|
| `org` | `fullappio` | GitHub owner of the forks |
| `patchBranch`, `releaseBranchPrefix` | `fullrevenue/main-patches`, `fullrevenue/release-` | branches (below) |
| `platforms` | `["android", "web"]` | rules, pins and checks marked `"platform": "ios"` or `"npm"` are skipped, and the paths a repo lists under `platformPaths` for those platforms leave the leak scan. iOS stays on RevenueCat's stock SDK (it sends every request to `proxyURL`); add `"ios"` when the iOS fork chain exists |
| `vars.brand`, `brandSlug`, `mainRepo`, `docsUrl`, `homepage` | `FullRevenue`, `fullrevenue`, `https://github.com/fullappio/fullrevenue`, its `docs/` | README text, markers (`<!-- fullrevenue:readme:start -->`), stamp folder `.fullrevenue/` |
| `vars.apiHost`, `assetsHost` | `https://up.vocostar.com` | default host baked into the SDKs |
| `vars.signingPublicKey` | `BV5ZcomVqOAyW2IczQw/M3JI7zs9tvMb5vKiY1f6uWE=` | Trusted Entitlements root key (Android fork) |
| `vars.mavenGroup`, `mavenRepoUrl`, `mavenR2Bucket`, `mavenR2AccountId` | `io.fullapp.fullrevenue`, `https://maven.fullapp.io`, `fullrevenue-maven`, FullApp account | static Maven repository on Cloudflare R2 |
| `vars.gitTagSuffix` | `-fullrevenue` | release tags and Maven versions (`11.5.0-fullrevenue`) |
| `leakPatterns` | RevenueCat API, events, diagnostics, paywall, ad, fallback and backup hosts, the CloudFront asset CDN, `revenuecat-static.com`, RevenueCat's signing key | the leak scan |

A self-hosted build for another server: `--var apiHost=https://iap.example.com --var signingPublicKey=<key>` (or `FULLREVENUE_FORK_API_HOST`, `FULLREVENUE_FORK_SIGNING_PUBLIC_KEY`).

## Rules

Rule types (`lib/rules.ts`): `replace` (string or regex, file globs, `done` marker), `json` (JSON Pointer set/remove), `rename`, `copy`, `write` (a file the fork adds, such as a test for a behaviour patch), `delete`, `license`, `banner`, `readme`, `context7`, `submodule`, `include` (a group from `_shared.json`). Any rule, pin or check may carry `platform`.

**Every rule is idempotent and loud.** A second run changes nothing. A rule whose target moved upstream fails with "Rule did not match … update the rule" unless it is `optional`. After the rules, the **leak scan** fails the repo if a RevenueCat host or RevenueCat's signing key is left in shipped code (tests, examples, docs and changelogs are excluded per repo).

**Pins between forks** (`lib/pins.ts`): each pin names the fork it depends on (`dep`), the files and a regex whose group 1 is the version. `follow: "fork"` rewrites it to the version the dependency fork carries on `fullrevenue/main-patches`; `follow: "upstream"` keeps upstream's number. The check fails when a pinned version has no `fullrevenue/release-<v>` branch or `<v>-fullrevenue` tag in the dependency fork, and follows each release branch down the chain (Flutter → hybrid-common 21.3.0 → Android 11.5.0).

## Branches

| Branch | What it is |
|---|---|
| `main` | RevenueCat's upstream release the fork started from. Nothing is built from it; `main...fullrevenue/main-patches` is exactly what FullRevenue changed. |
| `fullrevenue/main-patches` | The GitHub default branch: the patched tree visitors see and `sync-upstream.sh` opens pull requests into. |
| `fullrevenue/release-<v>` | An upstream release tag plus the pipeline commit (`apply.ts --base <v> --branch fullrevenue/release-<v> --commit`). Tags `<v>-fullrevenue`, GitHub Releases and Maven uploads are cut from these. |
| `upstream-sync` | Created by `sync-upstream.sh`; merged into the patch branch by pull request. |

## Static Maven repository on Cloudflare R2

The Android forks (`purchases-android`, `purchases-hybrid-common`) are published to `https://maven.fullapp.io`, the R2 bucket `fullrevenue-maven` in the FullApp Cloudflare account with that custom domain. `publish-maven.ts --repo <fork>`:

1. reads the checkout's version (`.version`) and publishes it as `<v>-fullrevenue` under `io.fullapp.fullrevenue`, refusing a version already on the repository (releases are immutable; `--force` overrides);
2. runs Gradle with `maven/static-repo.init.gradle`, which adds a file repository `staticRepo` to every project with `maven-publish`, so the fork's build files stay as upstream wrote them; `rules/<repo>.json` `maven` names the Gradle directory and modules;
3. fails when a POM or Gradle module file depends on `com.revenuecat.purchases` (a forked module must come from our group);
4. merges each `maven-metadata.xml` with the one already online, rewrites its checksums, uploads every file with `wrangler r2 object put --remote` (artifacts first, metadata last; wrangler uses the machine's OAuth login, no API token), and checks that every POM answers 200.

Needs JDK 21 for purchases-android 11.5.0 (its Paparazzi plugin; `JAVA_HOME`) and the Android SDK (`ANDROID_HOME`). Order on a new upstream release: purchases-android first, then hybrid-common (it resolves `io.fullapp.fullrevenue:purchases` from the repository), then the Flutter fork. The Maven Central path (`.github/workflows/release-maven.yml`) is kept for later.

## The README rule

`rules/<repo>.json` carries one `readme` rule for the repo's `README.md`. `apply.ts` renders it (`renderReadme`) into a block bounded by `<!-- fullrevenue:readme:start -->` and `<!-- fullrevenue:readme:end -->` at the top of the file: H1, one sentence saying what the fork is, badges, Install, Configure, a line about response signatures (`signingNote` overrides it for forks whose verification stays off), What FullRevenue adds, links, the trademark line, then the heading "Upstream README (RevenueCat's, unchanged)" with RevenueCat's README below, untouched. Sub-package READMEs get the shorter `banner` rule. `{{version}}` is the version to install and `{{forkVersion}}` the version the checkout declares. `check.ts` fails when the block differs from what the rule renders now.

## GitHub Releases

Each published version gets a Release on its `<v>-fullrevenue` tag, created after the artifacts are online:

```
gh release create <v>-fullrevenue --repo fullappio/<repo> --title <v>-fullrevenue --latest --notes-file <notes.md>
```

## Upstream workflows we delete

RevenueCat's own housekeeping workflows run in the forks too. A `delete` rule removes the ones that cannot work there, for example `.github/workflows/lock.yml` (`dessant/lock-threads` v2 rejects GitHub's current installation tokens).
