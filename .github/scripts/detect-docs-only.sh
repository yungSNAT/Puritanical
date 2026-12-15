#!/usr/bin/env bash
# Classify a pull_request diff as docs-only (safe to skip heavy multi-OS Node
# and Rust jobs) or full CI. Any uncertainty fails closed to docs_only=false.
# Pushes to main, schedules and manual runs always run full CI.
set -euo pipefail

sanitize_reason() {
  printf '%s' "$1" | tr -c 'A-Za-z0-9._/ ()-' '?'
}

emit() {
  local value=$1
  local reason
  reason=$(sanitize_reason "$2")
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

# Extract the "## Proof" section matching tools/src/readme_art/proof.rs:
# from the "## Proof" heading through the line before the next "## " heading.
extract_proof_section() {
  local rev=$1
  local raw
  if ! raw=$(git show "${rev}:README.md" 2>/dev/null); then
    return 1
  fi
  printf '%s\n' "$raw" | awk '
    $0 == "## Proof" { in_proof = 1; print; next }
    in_proof && /^## / { exit }
    in_proof { print }
  '
}

event_name="${EVENT_NAME:-}"
base_sha="${BASE_SHA:-}"
head_sha="${HEAD_SHA:-}"

if [[ "$event_name" != "pull_request" ]]; then
  emit false "event always runs full CI"
fi

if ! is_hex_sha "$base_sha" || ! is_hex_sha "$head_sha"; then
  emit false "missing or non-SHA commit reference"
fi
if ! git cat-file -e "${base_sha}^{commit}" 2>/dev/null || ! git cat-file -e "${head_sha}^{commit}" 2>/dev/null; then
  emit false "base or head commit missing from checkout"
fi

merge_bases=()
while IFS= read -r mb; do
  [[ -n "$mb" ]] && merge_bases+=("$mb")
done < <(git merge-base --all "$base_sha" "$head_sha" 2>/dev/null || true)

if [[ "${#merge_bases[@]}" -ne 1 ]] || ! is_hex_sha "${merge_bases[0]}"; then
  emit false "expected one merge base (found ${#merge_bases[@]})"
fi
merge_base="${merge_bases[0]}"

tmp_list=$(mktemp)
trap 'rm -f "$tmp_list"' EXIT

if ! git diff -z --no-renames --raw "$merge_base" "$head_sha" > "$tmp_list"; then
  emit false "git diff failed"
fi

count=0
readme_changed=0
while IFS= read -r -d '' meta; do
  if ! IFS= read -r -d '' changed_path; then
    emit false "malformed git diff output"
  fi
  count=$((count + 1))

  if [[ ! "$meta" =~ ^:([0-7]{6})\ ([0-7]{6})\ [0-9a-fA-F]+\ [0-9a-fA-F]+\ ([A-Z])$ ]]; then
    emit false "unexpected raw diff metadata"
  fi
  old_mode="${BASH_REMATCH[1]}"
  new_mode="${BASH_REMATCH[2]}"
  status="${BASH_REMATCH[3]}"

  case "$status" in
    A)
      if [[ "$old_mode" != "000000" || "$new_mode" != "100644" ]]; then
        emit false "added entry is not a regular non-executable file"
      fi
      ;;
    M)
      if [[ "$old_mode" != "100644" || "$new_mode" != "100644" ]]; then
        emit false "modified entry changed mode or is not a regular non-executable file"
      fi
      ;;
    *)
      emit false "diff status $status runs full CI"
      ;;
  esac

  if ! is_doc_path "$changed_path"; then
    emit false "non-doc path changed"
  fi

  if [[ "$changed_path" == "README.md" ]]; then
    if [[ "$status" != "M" ]]; then
      emit false "README.md added or replaced; running full CI"
    fi
    readme_changed=1
  fi
done < "$tmp_list"

if [[ "$count" -eq 0 ]]; then
  emit false "empty diff"
fi

if [[ "$readme_changed" -eq 1 ]]; then
  if ! base_proof=$(extract_proof_section "$merge_base") || ! head_proof=$(extract_proof_section "$head_sha"); then
    emit false "could not read README.md Proof section"
  fi
  if [[ "$base_proof" != "$head_proof" ]]; then
    emit false "README.md Proof section changed; running full CI"
  fi
fi

emit true "all $count changed file(s) are docs-only"
