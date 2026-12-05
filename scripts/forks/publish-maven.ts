/**
 * Publishes an Android-based fork to FullRevenue's static Maven repository: a Cloudflare R2 bucket served on a custom
 * domain (config.json `mavenRepoUrl`, `mavenR2Bucket`, `mavenR2AccountId`). prd/sdk-forks/PRD.md section 8.
 * The Maven Central path (.github/workflows/release-maven.yml) stays available for later.
 *
 *   node scripts/forks/publish-maven.ts --repo purchases-android                  # build, check, upload
 *   node scripts/forks/publish-maven.ts --repo purchases-hybrid-common --dry-run  # build and check only
 *   options: --workspace <dir>  --staging <dir> (default: a fresh temp dir)  --skip-build (reuse --staging)
 *            --force (overwrite a version that is already on the repository)  --jobs <n> (parallel uploads, default 6)
 *
 * The checkout must be clean (it is the fork's release branch, e.g. fullrevenue/release-11.5.0). Steps:
 *   1. version = the checkout's own version (rules/<repo>.json "version") + gitTagSuffix, e.g. 11.5.0-fullrevenue;
 *      a version whose POM is already on the repository is refused unless --force (releases are immutable);
 *   2. Gradle `publishAllPublicationsToStaticRepoRepository` (or the modules in rules "maven.modules") with
 *      maven/static-repo.init.gradle, which writes a plain Maven layout with .md5/.sha1/.sha256/.sha512 checksums;
 *   3. every POM and Gradle module file must name only our group for the artifacts we fork (no com.revenuecat.purchases);
 *   4. each artifact's maven-metadata.xml is merged with the one already on the repository (older versions kept);
 *   5. upload with `wrangler r2 object put --remote` (artifacts first, metadata last); wrangler uses the machine's
 *      OAuth login (no API token); WRANGLER=<command> overrides how wrangler is started;
 *   6. every uploaded POM must answer 200 on the public URL.
 * Needs JDK 17 (JAVA_HOME) and the Android SDK (ANDROID_HOME).
 */
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { loadConfig, loadSpec } from "./apply.ts";
import { git } from "./lib/rules.ts";
import { readVersion, workTree } from "./lib/pins.ts";

const HERE = dirname(fileURLToPath(import.meta.url));
const FORKED_UPSTREAM_GROUPS = ["com.revenuecat.purchases"];

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((n) => { const p = join(dir, n); return statSync(p).isDirectory() ? walk(p) : [p]; });
}
const hash = (alg: string, b: Buffer | string) => createHash(alg).update(b).digest("hex");
function writeChecksums(file: string) {
  const b = readFileSync(file);
  for (const alg of ["md5", "sha1", "sha256", "sha512"]) writeFileSync(`${file}.${alg}`, hash(alg, b));
}
const contentType = (f: string) =>
  /\.(md5|sha1|sha256|sha512|asc)$/.test(f) ? "text/plain" : f.endsWith(".pom") || f.endsWith(".xml") ? "application/xml"
  : f.endsWith(".module") || f.endsWith(".json") ? "application/json" : f.endsWith(".jar") ? "application/java-archive" : "application/octet-stream";
const cacheControl = (f: string) => (/maven-metadata\.xml/.test(f) ? "public, max-age=60" : "public, max-age=31536000, immutable");

async function fetchText(url: string): Promise<string | null> {
  const r = await fetch(url, { headers: { "cache-control": "no-cache" } });
  if (r.status === 404) return null;
  if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
  return r.text();
}

/** Union of the remote and staged <versions>; latest/release become the version just published. */
export function mergeMetadata(staged: string, remote: string | null, version: string): string {
  if (!remote) return staged;
  const versions = (s: string) => [...s.matchAll(/<version>([^<]+)<\/version>/g)].map((m) => m[1]!);
  const all = [...new Set([...versions(remote), ...versions(staged)])];
  return staged
    .replace(/<versions>[\s\S]*?<\/versions>/, `<versions>\n${all.map((v) => `      <version>${v}</version>`).join("\n")}\n    </versions>`)
    .replace(/<latest>[^<]*<\/latest>/, `<latest>${version}</latest>`)
    .replace(/<release>[^<]*<\/release>/, `<release>${version}</release>`);
}

function run(cmd: string, args: string[], opts: { cwd?: string; env?: NodeJS.ProcessEnv } = {}): Promise<{ code: number; out: string }> {
  return new Promise((res) => {
    const p = spawn(cmd, args, { cwd: opts.cwd, env: opts.env ?? process.env, shell: false });
    let out = "";
    p.stdout.on("data", (d) => (out += d)); p.stderr.on("data", (d) => (out += d));
    p.on("close", (code) => res({ code: code ?? 1, out }));
  });
}

async function main() {
  const argv = process.argv.slice(2);
  const get = (k: string) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : undefined; };
  const repo = get("--repo"); if (!repo) throw new Error("Pass --repo <fork>");
  const cfg = loadConfig(); const v = cfg.vars; const spec = loadSpec(repo);
  if (!spec.maven) throw new Error(`rules/${repo}.json has no "maven" section`);
  const workspace = resolve(get("--workspace") ?? resolve(HERE, "../../.."));
  const root = join(workspace, repo);
  if (git(root, ["status", "--porcelain", "--untracked-files=no"])) throw new Error(`${root} has uncommitted changes`);
  const own = readVersion(workTree(root), spec.version);
  if (!own || !/^\d+\.\d+\.\d+$/.test(own)) throw new Error(`${repo}: the checkout's version ${own} is not a release; check out the release branch`);
  const version = `${own}${v.gitTagSuffix}`;
  const groupPath = v.mavenGroup!.replace(/\./g, "/");
  const repoUrl = v.mavenRepoUrl!.replace(/\/$/, "");
  const sha = git(root, ["rev-parse", "HEAD"]);
  console.log(`== ${repo} ${version} from ${git(root, ["rev-parse", "--abbrev-ref", "HEAD"])} @${sha.slice(0, 12)} → ${repoUrl} (R2 ${v.mavenR2Bucket})`);

  const staging = resolve(get("--staging") ?? mkdtempSync(join(tmpdir(), `${v.brandSlug}-maven-`)));
  if (!argv.includes("--skip-build")) {
    const gradleDir = join(root, spec.maven.dir ?? ".");
    const tasks = spec.maven.modules?.length ? spec.maven.modules.map((m) => `${m}:publishAllPublicationsToStaticRepoRepository`) : ["publishAllPublicationsToStaticRepoRepository"];
    const args = ["--no-daemon", "--no-configuration-cache", "--console=plain", "-I", join(HERE, "maven", "static-repo.init.gradle"), `-PVERSION_NAME=${version}`, "-PRELEASE_SIGNING_ENABLED=false", ...(spec.maven.gradleArgs ?? []), ...tasks];
    console.log(`  gradle ${tasks.join(" ")} (staging ${staging})`);
    const r = spawnSync("./gradlew", args, { cwd: gradleDir, stdio: "inherit", env: { ...process.env, STATIC_REPO_DIR: staging } });
    if (r.status !== 0) throw new Error(`gradle failed (exit ${r.status})`);
  }

  const files = walk(staging).map((f) => relative(staging, f));
  const poms = files.filter((f) => f.endsWith(".pom"));
  if (!poms.length) throw new Error(`no POM in ${staging}`);
  const wrongGroup = files.filter((f) => !f.startsWith(groupPath + "/"));
  if (wrongGroup.length) throw new Error(`files outside ${v.mavenGroup}: ${wrongGroup.slice(0, 5).join(", ")}`);
  const wrongVersion = poms.filter((f) => !f.endsWith(`-${version}.pom`));
  if (wrongVersion.length) throw new Error(`POMs not at ${version}: ${wrongVersion.join(", ")}`);
  // A dependency on RevenueCat's group would pull the stock SDK (and its hosts) back in next to ours.
  const leaks: string[] = [];
  for (const f of files.filter((x) => x.endsWith(".pom") || x.endsWith(".module"))) {
    const s = readFileSync(join(staging, f), "utf8");
    for (const g of FORKED_UPSTREAM_GROUPS) if (s.includes(`<groupId>${g}</groupId>`) || s.includes(`"group": "${g}"`)) leaks.push(`${f} depends on ${g}`);
  }
  if (leaks.length) throw new Error(`dependencies on RevenueCat's group:\n  ${leaks.join("\n  ")}`);
  const artifacts = poms.map((f) => f.split("/").slice(-3, -2)[0]!);
  console.log(`  staged ${poms.length} artifact(s): ${artifacts.join(", ")}`);

  // Releases are immutable: refuse to overwrite one that is already public.
  const existing: string[] = [];
  for (const f of poms) if ((await fetch(`${repoUrl}/${f}`, { method: "HEAD" })).ok) existing.push(f);
  if (existing.length && !argv.includes("--force")) throw new Error(`already on ${repoUrl} (pass --force to overwrite): ${existing.join(", ")}`);

  for (const f of files.filter((x) => x.endsWith("/maven-metadata.xml"))) {
    const p = join(staging, f);
    const merged = mergeMetadata(readFileSync(p, "utf8"), await fetchText(`${repoUrl}/${f}`), version);
    writeFileSync(p, merged); writeChecksums(p);
  }
  if (argv.includes("--dry-run")) { console.log(`  dry run: ${files.length} file(s) in ${staging}, nothing uploaded`); return; }

  const wrangler = (process.env.WRANGLER ?? "npx --yes wrangler@4.170.0").split(" ");
  const env = { ...process.env, CLOUDFLARE_ACCOUNT_ID: v.mavenR2AccountId! };
  const isMeta = (f: string) => f.includes("maven-metadata.xml");
  const ordered = [...files.filter((f) => !isMeta(f)), ...files.filter(isMeta)];
  const jobs = Number(get("--jobs") ?? 6);
  let next = 0; let done = 0; const failed: string[] = [];
  const upload = async (f: string) => {
    for (let attempt = 1; attempt <= 3; attempt++) {
      const r = await run(wrangler[0]!, [...wrangler.slice(1), "r2", "object", "put", `${v.mavenR2Bucket}/${f}`, "--file", join(staging, f), "--content-type", contentType(f), "--cache-control", cacheControl(f), "--remote"], { env });
      if (r.code === 0) return;
      if (attempt === 3) { failed.push(`${f}: ${r.out.trim().split("\n").slice(-3).join(" ")}`); return; }
    }
  };
  // Metadata goes last, after every artifact it lists is in place.
  const nonMeta = ordered.filter((f) => !isMeta(f));
  const worker = async (list: string[]) => { while (next < list.length) { const f = list[next++]!; await upload(f); if (++done % 25 === 0) console.log(`  uploaded ${done}/${files.length}`); } };
  await Promise.all(Array.from({ length: jobs }, () => worker(nonMeta)));
  if (failed.length) throw new Error(`upload failed:\n  ${failed.join("\n  ")}`);
  next = 0; const meta = ordered.filter(isMeta);
  await Promise.all(Array.from({ length: jobs }, () => worker(meta)));
  if (failed.length) throw new Error(`upload failed:\n  ${failed.join("\n  ")}`);
  console.log(`  uploaded ${files.length} file(s)`);

  const missing: string[] = [];
  for (const f of poms) { const r = await fetch(`${repoUrl}/${f}`, { method: "HEAD" }); if (!r.ok) missing.push(`${f} (${r.status})`); }
  if (missing.length) throw new Error(`not served by ${repoUrl}: ${missing.join(", ")}`);
  console.log(`  every POM is served by ${repoUrl}`);
  writeFileSync(join(staging, "published.json"), JSON.stringify({ repo, version, commit: sha, artifacts, files: files.length }, null, 2));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch((e) => { console.error(`ERROR ${(e as Error).message}`); process.exit(1); });
