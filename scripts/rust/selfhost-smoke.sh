#!/usr/bin/env bash
# End-to-end smoke test of the Rust self-host packaging.
#
#   scripts/rust/selfhost-smoke.sh
#
# It builds deploy/docker/Dockerfile.rust, starts deploy/docker/docker-compose.rust.yml on a free
# localhost port with freshly generated signing/encryption keys, waits for /healthz, seeds one
# project/app/customer into the SQLite file (a throwaway Python container on the data volume, since
# the distroless image has no shell), then checks:
#
#   GET  /healthz                              -> {"ok":true}
#   GET  /v1/health                            -> {"status":"ok"}
#   GET  /auth/config                          -> edition self-hosted, signup closed
#   GET  /v1/subscribers/alias_smoke           -> 200 (public app key, SDK document)
#   POST /auth/login                           -> 200, fr_session cookie (PBKDF2 vector from tests)
#   GET  /v2/projects/proj_smoke/products      -> 200 (dashboard session, one product)
#   GET  /v2/projects/proj_smoke/products      -> 401 without the cookie
#
# Every container, volume and the smoke image are removed on exit, pass or fail.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
compose_file="$root/deploy/docker/docker-compose.rust.yml"
project="fullrevenue-smoke-$$"
image="fullrevenue:smoke-$$"
work="$(mktemp -d "${TMPDIR:-/tmp}/fullrevenue-smoke.XXXXXX")"

port="$(python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
)"
base="http://127.0.0.1:$port"

# 32 random bytes, base64: a valid Ed25519 seed and a valid AES-256-GCM key.
signing_key="$(openssl rand -base64 32 | tr -d '\n')"
encryption_key="$(openssl rand -base64 32 | tr -d '\n')"

export FULLREVENUE_IMAGE="$image"
export FULLREVENUE_PORT="$port"
export FULLREVENUE_SIGNING_KEY="$signing_key"
export FULLREVENUE_ENCRYPTION_KEY="$encryption_key"

compose() {
  docker compose -p "$project" -f "$compose_file" --ansi never "$@"
}

cleanup() {
  local status=$?
  if [ "$status" -ne 0 ]; then
    echo "--- smoke failed: compose state ---" >&2
    compose ps -a >&2 || true
    echo "--- smoke failed: last logs ---" >&2
    compose logs --no-color --tail=80 >&2 || true
  fi
  compose down --volumes --remove-orphans >/dev/null 2>&1 || true
  docker image rm --force "$image" >/dev/null 2>&1 || true
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

# Compact one-line result while still writing the body to a file for the jq assertions.
call() {
  local name="$1" method="$2" path="$3"
  shift 3
  local body="$work/$name.json" status
  status="$(curl -sS --max-time 10 -o "$body" -w '%{http_code}' -X "$method" "$@" "$base$path")"
  printf '  %-4s %-42s -> %s %s\n' "$method" "$path" "$status" \
    "$(tr -d '\n' <"$body" | cut -c1-150)" >&2
  printf '%s' "$status"
}

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

echo "== build"
echo "docker build -f deploy/docker/Dockerfile.rust -t $image $root"
docker build -f "$root/deploy/docker/Dockerfile.rust" -t "$image" "$root"

echo
echo "== start (project $project, port $port)"
echo "docker compose -p $project -f deploy/docker/docker-compose.rust.yml up -d"
compose up -d

echo "waiting for $base/healthz"
deadline=$((SECONDS + 180))
until curl -fsS --max-time 2 "$base/healthz" >/dev/null 2>&1; do
  if [ "$SECONDS" -ge "$deadline" ]; then
    fail "the server did not answer /healthz in 180 s"
  fi
  sleep 1
done

echo
echo "== seed (python:3.13-alpine on the data volume)"
docker run --rm -i --user 65532:65532 -v "${project}_fullrevenue-data:/data/db" python:3.13-alpine \
  python3 -c 'import sqlite3, sys
db = sqlite3.connect("/data/db/fullrevenue.db", timeout=10)
db.executescript(sys.stdin.read())
db.commit()' <<'SQL'
-- Password hash produced by Node 24 WebCrypto: PBKDF2-HMAC-SHA256("e2e-password-1"), 100000
-- iterations, salt 0x00..0x0f — the vector in crates/fr-api/tests/auth.rs.
insert into users (id, email, name, password_hash) values
  ('usr_smoke', 'smoke@fullrevenue.test', 'Smoke owner',
   'pbkdf2$100000$AAECAwQFBgcICQoLDA0ODw==$YZD1aGdRMKf5iQwEyzhKA5xkk0zoj8dwvWiSScbdJas=');
insert into projects (id, name) values ('proj_smoke', 'Smoke project');
insert into memberships (user_id, project_id, role) values ('usr_smoke', 'proj_smoke', 'admin');
insert into apps (id, project_id, name, type, bundle_id, public_key) values
  ('app_smoke', 'proj_smoke', 'Smoke iOS', 'app_store', 'app.fullrevenue.smoke', 'appl_smoke_public_key');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen,
                       original_application_version, original_purchase_date) values
  ('cus_smoke', 'proj_smoke', 'smoke_user', '2026-01-01T10:00:00.000Z', '2026-01-10T12:00:00.000Z',
   '1.0.0', '2026-01-01T00:00:00.000Z');
insert into customer_aliases (project_id, app_user_id, customer_id) values
  ('proj_smoke', 'alias_smoke', 'cus_smoke');
insert into products (id, project_id, app_id, store_identifier, type, display_name, duration) values
  ('prod_smoke', 'proj_smoke', 'app_smoke', 'smoke_monthly', 'subscription', 'Smoke Monthly', 'P1M');
SQL
echo "  seeded 1 user, 1 project, 1 app, 1 customer and 1 product"

echo
echo "== checks"
status="$(call health GET /healthz)"
[ "$status" = "200" ] || fail "/healthz answered $status"
jq -e '.ok == true' "$work/health.json" >/dev/null || fail "/healthz body: $(cat "$work/health.json")"

status="$(call sdk_health GET /v1/health)"
[ "$status" = "200" ] || fail "/v1/health answered $status"
jq -e '.status == "ok"' "$work/sdk_health.json" >/dev/null || fail "/v1/health body: $(cat "$work/sdk_health.json")"

status="$(call auth_config GET /auth/config)"
[ "$status" = "200" ] || fail "/auth/config answered $status"
jq -e '.edition == "self-hosted" and .signup == "closed" and .signed_in == false' \
  "$work/auth_config.json" >/dev/null || fail "/auth/config body: $(cat "$work/auth_config.json")"

status="$(call sdk_customer GET /v1/subscribers/alias_smoke -H 'Authorization: Bearer appl_smoke_public_key')"
[ "$status" = "200" ] || fail "/v1/subscribers answered $status"
jq -e '.subscriber.original_app_user_id == "smoke_user"
       and (.subscriber.subscriptions | type) == "object"' \
  "$work/sdk_customer.json" >/dev/null || fail "SDK document: $(cat "$work/sdk_customer.json")"

status="$(call login POST /auth/login -H 'content-type: application/json' -c "$work/cookies.txt" \
  -d '{"email":"smoke@fullrevenue.test","password":"e2e-password-1"}')"
[ "$status" = "200" ] || fail "login answered $status"
jq -e '.ok == true' "$work/login.json" >/dev/null || fail "login body: $(cat "$work/login.json")"
grep -q 'fr_session' "$work/cookies.txt" || fail "login set no fr_session cookie"

status="$(call products GET /v2/projects/proj_smoke/products -b "$work/cookies.txt")"
[ "$status" = "200" ] || fail "products answered $status"
jq -e '.object == "list" and (.items | length) == 1 and .items[0].id == "prod_smoke"' \
  "$work/products.json" >/dev/null || fail "products body: $(cat "$work/products.json")"

status="$(call products_anon GET /v2/projects/proj_smoke/products)"
[ "$status" = "401" ] || fail "products without a session answered $status, wanted 401"

echo
echo "PASS: Rust self-host stack served /healthz, /v1/health, /auth/config, an SDK subscriber"
echo "      with a public app key, and v2 products after password login."