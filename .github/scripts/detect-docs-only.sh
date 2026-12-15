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

# Extract the "## Proof" section to a file matching tools/src/readme_art/proof.rs:
# from the exact "## Proof" heading (stripping CR only immediately before LF,
# like Rust str::lines) through the line before the next "## " heading,
# preserving raw bytes and exact line terminators (including unterminated EOF
# lines). Rejects NUL bytes and checks every command status explicitly because
# Bash suppresses errexit inside conditional function calls.
extract_proof_to_file() {
  local rev=$1
  local raw_file=$2
  local out_file=$3
  local clean_file="${raw_file}.clean"
  if ! git show "${rev}:README.md" > "$raw_file" 2>/dev/null; then
    return 1
  fi
  local raw_bytes clean_bytes
  if ! raw_bytes=$(wc -c < "$raw_file"); then
    return 1
  fi
  if ! tr -d '\0' < "$raw_file" > "$clean_file"; then
    return 1
  fi
  if ! clean_bytes=$(wc -c < "$clean_file"); then
    return 1
  fi
  raw_bytes=${raw_bytes//[[:space:]]/}
  clean_bytes=${clean_bytes//[[:space:]]/}
  if [[ ! "$raw_bytes" =~ ^[0-9]+$ || ! "$clean_bytes" =~ ^[0-9]+$ ]]; then
    return 1
  fi
  if [[ "$raw_bytes" != "$clean_bytes" ]]; then
    return 1
  fi
  if ! iconv -f UTF-8 -t UTF-16BE < "$raw_file" > /dev/null 2>&1; then
    return 1
  fi
  if ! (
    LC_ALL=C
    in_proof=0
    consumed=0
    while true; do
      rc=0
      IFS= read -r line || rc=$?
      if [[ "$rc" -eq 0 ]]; then
        ended_with_lf=1
        consumed=$((consumed + ${#line} + 1))
      elif [[ "$rc" -eq 1 ]]; then
        ended_with_lf=0
        consumed=$((consumed + ${#line}))
        if [[ "$consumed" -ne "$raw_bytes" ]]; then
          exit 1
        fi
        if [[ -z "$line" ]]; then
          break
        fi
      else
        exit 1
      fi

      rust_line="$line"
      if [[ "$ended_with_lf" -eq 1 && "$rust_line" == *$'\r' ]]; then
        rust_line="${rust_line%$'\r'}"
      fi

      if [[ "$in_proof" -eq 0 ]]; then
        if [[ "$rust_line" == "## Proof" ]]; then
          in_proof=1
          if [[ "$ended_with_lf" -eq 1 ]]; then
            printf '%s\n' "$line" || exit 1
          else
            printf '%s' "$line" || exit 1
          fi
        fi
        if [[ "$ended_with_lf" -eq 0 ]]; then
          break
        fi
        continue
      fi

      if [[ "$rust_line" == "## "* ]]; then
        break
      fi

      if [[ "$ended_with_lf" -eq 1 ]]; then
        printf '%s\n' "$line" || exit 1
      else
        printf '%s' "$line" || exit 1
      fi
      if [[ "$ended_with_lf" -eq 0 ]]; then
        break
      fi
    done
  ) < "$raw_file" > "$out_file"; then
    return 1
  fi
}

check_diff_range() {
  local from_rev=$1
  local to_rev=$2
  local tmp_list="$tmp_dir/diff.raw"
  if ! git diff -z --no-renames --raw "$from_rev" "$to_rev" > "$tmp_list"; then
    emit false "git diff failed"
  fi

  local range_count=0
  local readme_changed=0
  while IFS= read -r -d '' meta; do
    if ! IFS= read -r -d '' changed_path; then
      emit false "malformed git diff output"
    fi
    range_count=$((range_count + 1))

    if [[ ! "$meta" =~ ^:([0-7]{6})\ ([0-7]{6})\ [0-9a-fA-F]+\ [0-9a-fA-F]+\ ([A-Z])$ ]]; then
      emit false "unexpected raw diff metadata"
    fi
    local old_mode="${BASH_REMATCH[1]}"
    local new_mode="${BASH_REMATCH[2]}"
    local status="${BASH_REMATCH[3]}"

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

  if [[ "$range_count" -eq 0 ]]; then
    emit false "empty diff"
  fi

  if [[ "$readme_changed" -eq 1 ]]; then
    if ! extract_proof_to_file "$from_rev" "$tmp_dir/base.readme" "$tmp_dir/base.proof" || \
       ! extract_proof_to_file "$to_rev" "$tmp_dir/head.readme" "$tmp_dir/head.proof"; then
      emit false "could not read or verify README.md Proof section"
    fi
    if ! cmp -s "$tmp_dir/base.proof" "$tmp_dir/head.proof"; then
      emit false "README.md Proof section changed; running full CI"
    fi
  fi

  last_count="$range_count"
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

if ! merge_base=$(git merge-base --all "$base_sha" "$head_sha" 2>/dev/null) || ! is_hex_sha "$merge_base"; then
  emit false "expected exactly one merge base"
fi

tmp_dir=$(mktemp -d)
trap 'rm -rf "$tmp_dir"' EXIT

last_count=0
check_diff_range "$merge_base" "$head_sha"

# When checked out on a PR merge commit (refs/pull/<n>/merge), also validate
# HEAD^1..HEAD so concurrent mode/type changes on the base branch fail closed.
if head_p2=$(git rev-parse --verify -q "HEAD^2" 2>/dev/null); then
  if [[ "$head_p2" != "$head_sha" ]]; then
    emit false "checked-out merge commit does not match PR head"
  fi
  if ! head_p1=$(git rev-parse --verify -q "HEAD^1" 2>/dev/null) || ! is_hex_sha "$head_p1"; then
    emit false "checked-out merge commit missing first parent"
  fi
  check_diff_range "$head_p1" "HEAD"
fi

emit true "all $last_count changed file(s) are docs-only"
