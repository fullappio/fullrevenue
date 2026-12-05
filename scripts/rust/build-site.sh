#!/usr/bin/env bash
# Build the Zola site and its Pagefind search index (Pagefind is a Rust binary).
set -euo pipefail
cd "$(dirname "$0")/../../apps/site-rust"

zola build
# The docs/blog templates inline-import /pagefind/pagefind.js; the index must exist before deploy.
if command -v pagefind >/dev/null 2>&1; then
  pagefind --site public --output-subdir pagefind
elif command -v pnpm >/dev/null 2>&1 && [ -x ../../node_modules/.bin/pagefind ]; then
  (cd ../.. && pnpm exec pagefind --site apps/site-rust/public --output-subdir pagefind)
else
  echo "pagefind not found: docs search would be broken" >&2
  exit 1
fi