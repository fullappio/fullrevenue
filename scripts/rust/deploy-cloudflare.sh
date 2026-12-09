#!/usr/bin/env bash
# Deploys a FullRevenue instance: the Rust Worker on Cloudflare, D1 as the database.
#
#   scripts/rust/deploy-cloudflare.sh --instance dev     --check     # resources and secrets, no changes
#   scripts/rust/deploy-cloudflare.sh --instance dev     --schema    # apply pending D1 migrations
#   scripts/rust/deploy-cloudflare.sh --instance dev     --deploy    # build, deploy, set secrets
#   scripts/rust/deploy-cloudflare.sh --instance dev     --smoke     # live checks against the host
#   scripts/rust/deploy-cloudflare.sh --instance prod       --all    # schema + deploy + smoke (Vocostar)
#   scripts/rust/deploy-cloudflare.sh --instance fullapp    --all    # schema + deploy + smoke (FullApp)
#   scripts/rust/deploy-cloudflare.sh --instance afrostream --all    # schema + deploy + smoke (Afrostream)
#
# Instances (prd/fullrevenue/PRD.md — always `up.<domain>` by default):
#   dev        → https://up.mabza.dev       Cloudflare account Mabza,      Worker/D1 fullrevenue-dev, R2 fullrevenue-dev-exports
#   prod       → https://up.vocostar.com    Cloudflare account Vocostar,   Worker/D1 fullrevenue,     R2 fullrevenue-exports
#   fullapp    → https://up.fullapp.io      Cloudflare account FullApp,    Worker/D1 fullrevenue,     R2 fullrevenue-exports
#   afrostream → https://up.afrostream.com  Cloudflare account Afrostream, Worker/D1 fullrevenue,     R2 fullrevenue-exports
#
# Authentication: CLOUDFLARE_API_TOKEN in CI (GitHub Actions), or wrangler's OAuth login locally.
# Values come from the environment or ~/.config/fullrevenue/instances.env, loaded by name and never printed:
#   FULLREVENUE_CF_ACCOUNT_DEV, FULLREVENUE_CF_ACCOUNT_PROD, FULLREVENUE_CF_ACCOUNT_FULLAPP, FULLREVENUE_CF_ACCOUNT_AFROSTREAM
#   FULLREVENUE_SIGNING_KEY                                   Ed25519 root key (all instances)
#   FULLREVENUE_ENCRYPTION_KEY_DEV, FULLREVENUE_ENCRYPTION_KEY_PROD, FULLREVENUE_ENCRYPTION_KEY_FULLAPP, FULLREVENUE_ENCRYPTION_KEY_AFROSTREAM
# Optional Worker secrets, set when present in that file: FULLREVENUE_STRIPE_CONNECT_*,
# FULLREVENUE_GOOGLE_OAUTH_CLIENT_*, FULLREVENUE_LICENSE_KEY.
#
# The committed crates/fr-api-worker/wrangler.toml keeps placeholders; this script writes the
# real per-instance config to crates/fr-api-worker/wrangler.deploy.<instance>.toml (gitignored).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
env_file="${FULLREVENUE_INSTANCES_ENV:-$HOME/.config/fullrevenue/instances.env}"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

instance=""
action=""
while [ $# -gt 0 ]; do
  case "$1" in
    --instance) instance="${2:-}"; shift 2 ;;
    --check|--schema|--deploy|--smoke|--all) action="$1"; shift ;;
    *) sed -n '2,24p' "$0"; exit 1 ;;
  esac
done
[ -n "$action" ] || { sed -n '2,24p' "$0"; exit 1; }

case "$instance" in
  dev)
    worker="fullrevenue-dev"; db="fullrevenue-dev"; bucket="fullrevenue-dev-exports"
    host="up.mabza.dev"; mail_domain="mabza.dev"
    account_var="FULLREVENUE_CF_ACCOUNT_DEV"; enc_var="FULLREVENUE_ENCRYPTION_KEY_DEV"
    # Every enterprise feature, without a licence: this is the development instance.
    ee_dev="true" ;;
  prod)
    worker="fullrevenue"; db="fullrevenue"; bucket="fullrevenue-exports"
    host="up.vocostar.com"; mail_domain="vocostar.com"
    account_var="FULLREVENUE_CF_ACCOUNT_PROD"; enc_var="FULLREVENUE_ENCRYPTION_KEY_PROD"
    ee_dev="" ;;
  fullapp)
    worker="fullrevenue"; db="fullrevenue"; bucket="fullrevenue-exports"
    host="up.fullapp.io"; mail_domain="fullapp.io"
    account_var="FULLREVENUE_CF_ACCOUNT_FULLAPP"; enc_var="FULLREVENUE_ENCRYPTION_KEY_FULLAPP"
    ee_dev="" ;;
  afrostream)
    worker="fullrevenue"; db="fullrevenue"; bucket="fullrevenue-exports"
    host="up.afrostream.com"; mail_domain="afrostream.com"
    account_var="FULLREVENUE_CF_ACCOUNT_AFROSTREAM"; enc_var="FULLREVENUE_ENCRYPTION_KEY_AFROSTREAM"
    ee_dev="" ;;
  *) die "--instance dev|prod|fullapp|afrostream" ;;
esac

if [ -r "$env_file" ]; then
  set -a
  # shellcheck disable=SC1090
  . "$env_file"
  set +a
fi
CLOUDFLARE_ACCOUNT_ID="${!account_var:-}"
[ -n "$CLOUDFLARE_ACCOUNT_ID" ] || die "$account_var is not set (environment or $env_file)"
export CLOUDFLARE_ACCOUNT_ID
if [ -z "${CLOUDFLARE_API_TOKEN:-}" ]; then
  unset CLOUDFLARE_API_TOKEN
fi

wrangler() { pnpm exec wrangler "$@"; }
deploy_config="crates/fr-api-worker/wrangler.deploy.$instance.toml"

database_id() {
  wrangler d1 list --json 2>/dev/null | DB_NAME="$db" node -e '
    let s = ""; process.stdin.on("data", d => s += d).on("end", () => {
      const m = JSON.parse(s).find(x => x.name === process.env.DB_NAME);
      if (m) console.log(m.uuid);
    });'
}

write_config() {
  local id
  id="$(database_id)"
  [ -n "$id" ] || die "D1 database $db not found in the account (wrangler d1 create $db)"
  WORKER="$worker" DB="$db" DB_ID="$id" BUCKET="$bucket" HOST="$host" MAIL="$mail_domain" EE_DEV="$ee_dev" \
    node - crates/fr-api-worker/wrangler.toml "$deploy_config" <<'NODE'
const fs = require("node:fs");
const [, , src, dst] = process.argv;
const e = process.env;
const swap = (text, from, to) => {
  if (!text.includes(from)) throw new Error(`wrangler.toml no longer contains: ${from}`);
  return text.replace(from, to);
};
let c = fs.readFileSync(src, "utf8");
c = swap(c, 'name = "fullrevenue"', `name = "${e.WORKER}"`);
c = swap(c, 'FULLREVENUE_EDITION = "cloud"', 'FULLREVENUE_EDITION = "self-hosted"' +
  (e.EE_DEV ? '\nFULLREVENUE_EE_DEV = "true"' : ""));
c = swap(c, 'FULLREVENUE_API_URL = "https://up.vocostar.com"', `FULLREVENUE_API_URL = "https://${e.HOST}"`);
c = swap(c, 'FULLREVENUE_PUBLIC_URL = "https://up.vocostar.com"', `FULLREVENUE_PUBLIC_URL = "https://${e.HOST}"`);
c = swap(c, 'database_name = "fullrevenue"', `database_name = "${e.DB}"\nmigrations_dir = "../../packages/db/migrations-sqlite"`);
c = swap(c, 'database_id = "00000000-0000-0000-0000-000000000000"', `database_id = "${e.DB_ID}"`);
c = swap(c, 'bucket_name = "fullrevenue-exports-placeholder"', `bucket_name = "${e.BUCKET}"`);
c = swap(c, 'allowed_sender_addresses = ["no-reply@vocostar.com", "hello@vocostar.com"]',
  `allowed_sender_addresses = ["no-reply@${e.MAIL}", "hello@${e.MAIL}"]`);
// The instance's host, as a Worker custom domain (Cloudflare creates the DNS record).
c = swap(c, 'compatibility_date = "2025-09-01"', `compatibility_date = "2025-09-01"\nroutes = [{ pattern = "${e.HOST}", custom_domain = true }]`);
fs.writeFileSync(dst, c);
NODE
}

check() {
  say "== instance $instance → https://$host (Worker $worker, D1 $db, R2 $bucket)"
  say "  wrangler: $(wrangler --version 2>/dev/null | tail -1)"
  say "  login:    $(wrangler whoami 2>/dev/null | grep -c "$CLOUDFLARE_ACCOUNT_ID" >/dev/null && echo 'OAuth, account visible' || echo 'account not visible')"
  say "  D1:       $([ -n "$(database_id)" ] && echo present || echo missing)"
  say "  R2:       $(wrangler r2 bucket list 2>/dev/null | grep -qE "^name: +$bucket\$" && echo present || echo missing)"
  for name in FULLREVENUE_SIGNING_KEY "$enc_var"; do
    say "  $name: $([ -n "${!name:-}" ] && echo set || echo '<unset>')"
  done
  say "  schema files: $(ls packages/db/migrations-sqlite/*.sql | xargs -n1 basename | tr '\n' ' ')"
}

schema() {
  write_config
  say "== D1 migrations ($db)"
  wrangler d1 migrations apply "$db" --remote -y --config "$deploy_config"
}

put_secrets() {
  local file
  file="$(mktemp)"
  chmod 600 "$file"
  FULLREVENUE_ENCRYPTION_KEY="${!enc_var:-}" node - "$file" <<'NODE'
const fs = require("node:fs");
const names = [
  "FULLREVENUE_SIGNING_KEY", "FULLREVENUE_ENCRYPTION_KEY", "FULLREVENUE_LICENSE_KEY",
  "FULLREVENUE_STRIPE_CONNECT_CLIENT_ID", "FULLREVENUE_STRIPE_CONNECT_SECRET_KEY",
  "FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET",
  "FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID", "FULLREVENUE_GOOGLE_OAUTH_CLIENT_SECRET",
];
const out = {};
for (const n of names) if (process.env[n]) out[n] = process.env[n];
for (const n of ["FULLREVENUE_SIGNING_KEY", "FULLREVENUE_ENCRYPTION_KEY"])
  if (!out[n]) { console.error(`missing ${n}`); process.exit(1); }
fs.writeFileSync(process.argv[2], JSON.stringify(out));
console.log("  secrets: " + Object.keys(out).join(", "));
NODE
  local status=0
  wrangler secret bulk "$file" --config "$deploy_config" >/dev/null || status=$?
  rm -f "$file"
  return "$status"
}

deploy() {
  write_config
  if [ "${FULLREVENUE_SKIP_DASHBOARD_BUILD:-0}" = "1" ] && [ -f apps/dashboard-rust/dist/index.html ]; then
    say "== dashboard (reusing prebuilt dist)"
  else
    command -v wasm-opt >/dev/null || die "wasm-opt (binaryen) is needed for the dashboard build"
    say "== dashboard"
    scripts/rust/build-dashboard.sh
  fi
  say "== Worker $worker → https://$host"
  WASM_BINDGEN_BIN=wasm-bindgen wrangler deploy --config "$deploy_config"
  say "== secrets"
  put_secrets
}

smoke() {
  local base="https://$host" tmp code
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$tmp'" EXIT
  say "== smoke $base"
  code=$(curl -s -o "$tmp/health" -w '%{http_code}' "$base/healthz")
  say "  /healthz: $code $(head -c 120 "$tmp/health")"
  [ "$code" = 200 ] || die "healthz failed"
  code=$(curl -s -o "$tmp/config" -w '%{http_code}' "$base/auth/config")
  say "  /auth/config: $code $(head -c 160 "$tmp/config")"
  [ "$code" = 200 ] || die "auth/config failed"
  code=$(curl -s -o "$tmp/key" -w '%{http_code}' "$base/.well-known/fullrevenue-signing-key")
  say "  signing key: $code $(head -c 160 "$tmp/key")"
  code=$(curl -s -o /dev/null -w '%{http_code}' "$base/v1/subscribers/smoke" -H 'Authorization: Bearer appl_smoke_not_a_key')
  say "  SDK call with an unknown key: $code (401 expected)"
  [ "$code" = 401 ] || die "the SDK API did not refuse an unknown key"
  code=$(curl -s -o /dev/null -w '%{http_code}' "$base/login")
  say "  dashboard /login: $code"
  [ "$code" = 200 ] || die "dashboard not served"
}

case "$action" in
  --check) check ;;
  --schema) schema ;;
  --deploy) deploy ;;
  --smoke) smoke ;;
  --all) schema; deploy; smoke ;;
esac
