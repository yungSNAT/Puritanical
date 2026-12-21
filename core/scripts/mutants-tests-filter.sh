#!/usr/bin/env bash
# Mutation test the test-runner filter and list the mutants it lets through.
# Run from the repository root in a disposable checkout: it edits the source in place.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo install --locked cargo-mutants --version 27.1.0 >/dev/null 2>&1
code=0
cargo mutants --in-place --no-config --file src/filters/tests_filter.rs >/dev/null 2>&1 || code=$?
echo "cargo-mutants exit $code"
git diff --quiet HEAD -- src
for kind in caught missed timeout unviable; do
  echo "== $kind: $(wc -l < "mutants.out/$kind.txt")"
done
for kind in missed timeout; do
  echo "== $kind"
  cat "mutants.out/$kind.txt"
done
