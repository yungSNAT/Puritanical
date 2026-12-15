#!/usr/bin/env bash
# Classify a push or pull_request diff as docs-only (safe to skip heavy code
# and Rust jobs) or full CI. Any uncertainty fails closed to docs_only=false.
set -euo pipefail

emit() {
  local value=$1
  local reason=$2
  echo "docs_only=$value ($reason)"
  if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
    printf 'docs_only=%s\n' "$value" >> "$GITHUB_OUTPUT"
  fi
  exit 0
}

is_hex_sha() {
  [[ "$1" =~ ^[0-9a-fA-F]{40}$ ]]
}

is_doc_path() {
  local path=$1
  case "$path" in
    ""|/*|..|../*|*/..|*/../*) return 1 ;;
  esac
  case "$path" in
    README.md|CHANGELOG.md|CODE_OF_CONDUCT.md|CONTRIBUTING.md|INSTALL.md|LICENSE|NOTICE|PORTING.md|SECURITY.md|SUPPORT.md|llms.txt|.github/PULL_REQUEST_TEMPLATE.md|.github/FUNDING.yml|assets/badge.svg|assets/logo.png|assets/logo.svg|assets/thumbnail.png)
      return 0
      ;;
  esac
  if [[ "$path" =~ ^docs/([A-Za-z0-9._-]+/)*[A-Za-z0-9._-]+\.(md|txt|svg|png|jpg|jpeg|webp)$ ]]; then
    return 0
  fi
  if [[ "$path" =~ ^\.github/ISSUE_TEMPLATE/[A-Za-z0-9._-]+\.(md|yml|yaml)$ ]]; then
    return 0
  fi
  if [[ "$path" =~ ^\.github/assets/([A-Za-z0-9._-]+/)*[A-Za-z0-9._-]+\.(svg|png|txt)$ ]]; then
    return 0
  fi
  return 1
}

event_name="${EVENT_NAME:-}"
base_sha="${BASE_SHA:-}"
head_sha="${HEAD_SHA:-}"
zero_sha="0000000000000000000000000000000000000000"

case "$event_name" in
  pull_request|push) ;;
  *) emit false "event '$event_name' always runs full CI" ;;
esac

if ! is_hex_sha "$base_sha" || ! is_hex_sha "$head_sha"; then
  emit false "missing or non-SHA commit reference"
fi
if [[ "$base_sha" == "$zero_sha" ]]; then
  emit false "zero base SHA"
fi
if ! git cat-file -e "${base_sha}^{commit}" 2>/dev/null || ! git cat-file -e "${head_sha}^{commit}" 2>/dev/null; then
  emit false "base or head commit missing from checkout"
fi

if [[ "$event_name" == "pull_request" ]]; then
  diff_args=("${base_sha}...${head_sha}")
else
  diff_args=("$base_sha" "$head_sha")
fi

tmp_list=$(mktemp)
trap 'rm -f "$tmp_list"' EXIT

if ! git diff -z --no-renames --name-status "${diff_args[@]}" > "$tmp_list"; then
  emit false "git diff failed"
fi

count=0
while IFS= read -r -d '' status; do
  if ! IFS= read -r -d '' changed_path; then
    emit false "malformed git diff output"
  fi
  count=$((count + 1))
  case "$status" in
    A|M) ;;
    *) emit false "diff status '$status' runs full CI ($changed_path)" ;;
  esac
  if ! is_doc_path "$changed_path"; then
    emit false "non-doc path changed: $changed_path"
  fi
done < "$tmp_list"

if [[ "$count" -eq 0 ]]; then
  emit false "empty diff"
fi

emit true "all $count changed file(s) are docs-only"
