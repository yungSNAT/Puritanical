#!/usr/bin/env bash
# ./install.sh [flags] runs the local installer or the published npm release.
set -euo pipefail

if ! command -v node >/dev/null 2>&1; then
  echo "puritanical: Node.js ≥18 is required. Install from https://nodejs.org and re-run." >&2
  exit 1
fi

if [ -n "${BASH_SOURCE[0]:-}" ]; then
  script_dir="$(dirname -- "${BASH_SOURCE[0]}")"
  if [ -f "$script_dir/bin/install.js" ]; then
    exec node "$script_dir/bin/install.js" "$@"
  fi
fi

if ! command -v npx >/dev/null 2>&1; then
  echo "puritanical: npx not found (ships with npm). Install Node.js ≥18 from https://nodejs.org." >&2
  exit 1
fi

exec npx -y @yungsnat/puritanical@latest "$@"
