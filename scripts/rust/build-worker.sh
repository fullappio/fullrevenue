#!/usr/bin/env bash
# Builds the production Worker with the D1 backend.
#
# `wrangler dev`/`deploy` run this from whatever directory they were invoked in; `worker-build`
# resolves a Cargo manifest from its own working directory, so the crate path is computed here.
#
#   WASM_BINDGEN_BIN=wasm-bindgen scripts/rust/build-worker.sh
#
# `WASM_BINDGEN_BIN` is needed when GitHub's release download is unavailable: `worker-build` then
# uses the `wasm-bindgen` already on PATH (the version `Cargo.lock` pins).
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root/crates/fr-api-worker"
if [ "${FULLREVENUE_SKIP_WORKER_BUILD:-0}" = "1" ] && [ -f build/index.js ]; then
  echo "Reusing prebuilt Worker in crates/fr-api-worker/build"
  exit 0
fi
exec worker-build --release
