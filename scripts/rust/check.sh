#!/usr/bin/env bash
# One command for the migration's block gates. Run from anywhere.
#
#   scripts/rust/check.sh            fmt, clippy, tests, wasm checks, dashboard build
#   scripts/rust/check.sh --fast          fmt, tests only
#   CARGO_JOBS=2 scripts/rust/check.sh    fewer test binaries at once (a loaded machine)
#
# The Worker crate is excluded from native clippy/tests: it is a wasm-only cdylib and is checked with
# `cargo check --target wasm32-unknown-unknown` (and worker-build) instead.
set -euo pipefail
cd "$(dirname "$0")/../.."

FAST=0
[ "${1:-}" = "--fast" ] && FAST=1

echo "== rustfmt"
cargo fmt --all --check

if [ "$FAST" = "0" ]; then
  echo "== clippy (native)"
  cargo clippy --workspace --exclude fr-api-worker --all-targets -- -D warnings
fi

echo "== tests"
# Every database suite runs on a temp SQLite file (no server, no container).
cargo test --workspace --exclude fr-api-worker ${CARGO_JOBS:+--jobs "$CARGO_JOBS"}

if [ "$FAST" = "0" ]; then
  echo "== wasm32 checks"
  for p in fr-core fr-db fr-api fr-stores fr-charts fr-onboardings fr-links; do
    cargo check -p "$p" --target wasm32-unknown-unknown
  done
  if [ -f crates/fr-api-worker/Cargo.toml ]; then
    cargo check -p fr-api-worker --target wasm32-unknown-unknown
  fi

  if [ -f apps/dashboard-rust/Trunk.toml ]; then
    echo "== dashboard (Leptos) release build + wasm-opt"
    scripts/rust/build-dashboard.sh
  fi
fi

echo "== all gates passed"