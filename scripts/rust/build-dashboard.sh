#!/usr/bin/env bash
# Build the Leptos dashboard for Workers assets: trunk (wasm-bindgen) then wasm-opt.
#
# Cloudflare Workers rejects any static asset above 25 MiB; the unstripped Leptos wasm is ~31 MiB.
# `wasm-opt -Oz` takes it to ~8.5 MiB. Trunk runs wasm-opt itself when the binary is on PATH; this
# script guarantees it runs and overwrites the same filename (the wasm-bindgen glue references it).
set -euo pipefail
cd "$(dirname "$0")/../../apps/dashboard-rust"

trunk build --release --dist dist

wasm="$(find dist -name '*_bg.wasm' | head -1)"
if [ -z "$wasm" ]; then
  echo "no *_bg.wasm in dist" >&2
  exit 1
fi
if command -v wasm-opt >/dev/null 2>&1; then
  before=$(stat -c%s "$wasm")
  wasm-opt -Oz --strip-debug --strip-producers "$wasm" -o "$wasm.opt"
  mv "$wasm.opt" "$wasm"
  after=$(stat -c%s "$wasm")
  gz=$(gzip -9 -n -c "$wasm" | wc -c)
  echo "dashboard wasm: $before → $after bytes raw, $gz bytes gzip"
  test "$after" -le 26214400
else
  echo "wasm-opt not found: the wasm may exceed the 25 MiB Workers asset limit" >&2
  exit 1
fi