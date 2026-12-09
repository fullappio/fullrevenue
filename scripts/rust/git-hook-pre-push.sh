#!/usr/bin/env bash
# Git pre-push hook for FullRevenue (installed into .git/hooks/pre-push).
# Uses local Wrangler OAuth auth (no Cloudflare API token required):
#   - push to dev  -> deploys https://up.mabza.dev (Mabza, dev tests)
#   - push to main -> deploys https://up.vocostar.com (Vocostar), https://up.fullapp.io (FullApp), AND https://up.afrostream.com (Afrostream)
#
# Set FULLREVENUE_SKIP_DEPLOY=1 to skip deployment on a push.
set -euo pipefail

[ "${FULLREVENUE_SKIP_DEPLOY:-0}" = "1" ] && exit 0

root="$(git rev-parse --show-toplevel)"
cd "$root"

deploy_dev=0
deploy_main=0
while read -r _local_ref local_sha remote_ref _remote_sha; do
  [ "$local_sha" = "0000000000000000000000000000000000000000" ] && continue
  case "$remote_ref" in
    refs/heads/dev)  deploy_dev=1 ;;
    refs/heads/main) deploy_main=1 ;;
  esac
done

[ "$deploy_dev" = "0" ] && [ "$deploy_main" = "0" ] && exit 0

# Ensure wasm-opt from trunk cache is on PATH if not already installed globally.
if ! command -v wasm-opt >/dev/null 2>&1; then
  for d in "$HOME/.cache/trunk"/wasm-opt-*/bin /tmp/opencode/binaryen-*/bin; do
    [ -x "$d/wasm-opt" ] && export PATH="$d:$PATH" && break
  done
fi

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/opencode/rd-target}"
export CARGO_INCREMENTAL=0
unset CLOUDFLARE_API_TOKEN

built=0
run_deploy() {
  local inst="$1"
  if [ "$built" = "1" ]; then
    FULLREVENUE_SKIP_DASHBOARD_BUILD=1 FULLREVENUE_SKIP_WORKER_BUILD=1 \
      scripts/rust/deploy-cloudflare.sh --instance "$inst" --all
  else
    scripts/rust/deploy-cloudflare.sh --instance "$inst" --all
    built=1
  fi
}

if [ "$deploy_dev" = "1" ]; then
  echo "== pre-push: deploying dev -> https://up.mabza.dev (Mabza)"
  run_deploy dev
fi

if [ "$deploy_main" = "1" ]; then
  echo "== pre-push: deploying main -> https://up.vocostar.com (Vocostar) + https://up.fullapp.io (FullApp) + https://up.afrostream.com (Afrostream)"
  run_deploy prod
  run_deploy fullapp
  run_deploy afrostream
fi
