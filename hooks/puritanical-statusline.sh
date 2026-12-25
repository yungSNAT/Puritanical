#!/bin/bash
# puritanical — statusline badge for Claude Code
#
# Usage in ~/.claude/settings.json:
#   "statusLine": { "type": "command", "command": "bash /path/to/puritanical-statusline.sh" }

# Force C locale for byte-exact read caps, ASCII classes and '.' decimal printf.
LC_ALL=C
export LC_ALL

CONFIG_DIR="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
FLAG="$CONFIG_DIR/.puritanical-active"

# Drain Claude's statusline JSON from stdin (carries rate_limits.* — the same
# 5h/weekly figures /usage shows). Read before any early exit so the pipe closes.
IFS= read -r -d '' INPUT || true

# Refuse symlinks — local attacker could point flag at ~/.ssh/id_rsa and have
# the statusline render its bytes to the terminal every keystroke.
[ -L "$FLAG" ] && exit 0
[ ! -f "$FLAG" ] && exit 0

# Bounded byte reader using pure Bash builtins; avoids external head/tr/grep.
read_bytes() {  # $1 = path, $2 = max bytes, $3 = stop on NUL (0|1) -> OUT, HAS_NUL
  OUT=""
  HAS_NUL=0
  local remaining=$2 stop_on_nul=$3 chunk rc
  {
    while [ "$remaining" -gt 0 ]; do
      rc=0
      IFS= read -r -d '' -n "$remaining" chunk || rc=$?
      OUT="${OUT}${chunk}"
      [ "$rc" -ne 0 ] && break
      if [ "${#chunk}" -lt "$remaining" ]; then
        HAS_NUL=1
        [ "$stop_on_nul" -eq 1 ] && break
      fi
      remaining=$(( remaining - ${#chunk} - 1 ))
    done < "$1"
  } 2>/dev/null
}

to_lower() {  # $1 = string -> OUT (Bash 3.2 safe ASCII lowercase)
  if [ "${BASH_VERSINFO[0]}" -ge 4 ]; then
    OUT="${1,,}"
    return 0
  fi
  local s=$1 ch idx
  local upper="ABCDEFGHIJKLMNOPQRSTUVWXYZ"
  local lower="abcdefghijklmnopqrstuvwxyz"
  OUT=""
  while [ -n "$s" ]; do
    ch="${s%"${s#?}"}"
    s="${s#?}"
    if [[ $upper == *"$ch"* ]]; then
      idx="${upper%%"$ch"*}"
      ch="${lower:${#idx}:1}"
    fi
    OUT="${OUT}${ch}"
  done
}

# Hard-cap at 64 bytes, strip non-alphanumeric-dash — blocks terminal-escape injection.
read_bytes "$FLAG" 64 0
to_lower "$OUT"
MODE="${OUT//[!a-z0-9-]/}"

# Whitelist — render nothing for unknown values rather than echo attacker bytes.
case "$MODE" in
  off|on) ;;
  *) exit 0 ;;
esac

# Bash >= 4.2 provides epoch seconds via printf '%(%s)T' without spawning date.
HAS_STRFTIME=0
if [ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 2 ]; }; then
  HAS_STRFTIME=1
fi

# Plan rate-limit usage from Claude's stdin JSON (rate_limits.{five_hour,seven_day}).
# Present only for Pro/Max after the first API response — absent renders nothing.
# Pure Bash scoping (no jq/grep/node dep): each window object is single-line with
# no nested braces, and [0-9]+(\.[0-9]+)? guarantees a valid unsigned decimal — no escapes.
NL=$'\n'
scope() {  # $1 = window key, $2 = inner field -> SCOPE_OUT (unsigned decimal, or empty)
  SCOPE_OUT=""
  local key="\"$1\":{" field="\"$2\":"
  # Fast literal guards avoid regex work and O(n^2) scans on unclosed/absent input.
  [[ $INPUT == *"$key"* && $INPUT == *"$field"* && $INPUT == *'}'* ]] || return 0
  local num_re="[0-9]+(\\.[0-9]+)?"
  local obj_re="\"$1\":\\{[^}${NL}]*\"$2\":${num_re}([^0-9.}${NL}][^}${NL}]*)?\\}"
  local field_re="\"$2\":(${num_re})([^0-9.]|$)"
  # Match leftmost valid single-line object in C regexec, then extract its first value.
  if [[ $INPUT =~ $obj_re && ${BASH_REMATCH[0]} =~ $field_re ]]; then
    SCOPE_OUT="${BASH_REMATCH[1]}"
  fi
}

bar() {  # $1 = integer pct -> BAR_OUT (10-char █/░ loading bar)
  local p=$1 filled empty f e
  BAR_OUT=""
  [[ $p =~ ^[0-9]+$ ]] || return 0
  filled=$(( 10#$p / 10 )); [ "$filled" -gt 10 ] && filled=10
  empty=$(( 10 - filled ))
  [ "$filled" -gt 0 ] && { printf -v f "%${filled}s"; BAR_OUT="${f// /█}"; }
  [ "$empty"  -gt 0 ] && { printf -v e "%${empty}s";  BAR_OUT="${BAR_OUT}${e// /░}"; }
}

until_str() {  # $1 = reset epoch -> UNTIL_OUT ("3d4h"/"2h14m"/"12m", empty if past/absent)
  UNTIL_OUT=""
  local ts=${1%.*}
  [[ $ts =~ ^[0-9]+$ ]] || return 0
  local s d h m now
  if [ "$HAS_STRFTIME" -eq 1 ]; then
    printf -v now '%(%s)T' -1
  else
    now=$(date +%s)
  fi
  s=$(( 10#$ts - 10#$now )); [ "$s" -le 0 ] && return
  d=$(( s/86400 )); h=$(( (s%86400)/3600 )); m=$(( (s%3600)/60 ))
  if   [ "$d" -gt 0 ]; then printf -v UNTIL_OUT '%dd%dh' "$d" "$h"
  elif [ "$h" -gt 0 ]; then printf -v UNTIL_OUT '%dh%dm' "$h" "$m"
  else printf -v UNTIL_OUT '%dm' "$m"; fi
}

seg() {  # $1 = label, $2 = window key -> SEG_OUT (" Label: <bar> NN% ⟳<until>" or empty)
  SEG_OUT=""
  local pct
  scope "$2" used_percentage
  pct=${SCOPE_OUT%.*}
  [[ $pct =~ ^[0-9]+$ ]] || return 0
  pct=$(( 10#$pct ))
  scope "$2" resets_at
  until_str "$SCOPE_OUT"
  bar "$pct"
  printf -v SEG_OUT ' %s: %s %s%%%s' "$1" "$BAR_OUT" "$pct" "${UNTIL_OUT:+ ⟳$UNTIL_OUT}"
}

seg Session five_hour
S="$SEG_OUT"
seg Weekly seven_day
W="$SEG_OUT"
LIMITS="$S"
[ -n "$W" ] && LIMITS="${LIMITS}${LIMITS:+ |}$W"

# API-key users get no rate_limits in stdin — fall back to session cost.
# Plan users pay no per-token cost, so show it only when no limits rendered.
# LC_ALL=C above forces '.' decimal so printf parses the JSON float in any locale.
if [ -z "$LIMITS" ]; then
  scope cost total_cost_usd
  [ -n "$SCOPE_OUT" ] && printf -v LIMITS ' Session: $%.2f' "$SCOPE_OUT"
fi

# Input-side savings from the tool-output compressor ledger. Measured (chars
# actually elided), not estimated — unlike an output-side counter, this one has
# a real baseline. Digits-only extract; symlink-refused like the mode flag.
STATS="$CONFIG_DIR/.puritanical-compress-stats.json"
if [ -f "$STATS" ] && [ ! -L "$STATS" ]; then
  read_bytes "$STATS" 256 1
  if [ "$HAS_NUL" -eq 0 ] && [[ $OUT =~ \"savedChars\":([0-9]+)([^0-9.]|$) ]]; then
    SAVED="${BASH_REMATCH[1]}"
    if [[ $SAVED =~ ^[0-9]+$ ]] && [ "$SAVED" -gt 0 ] 2>/dev/null; then
      TOK=$(( 10#$SAVED / 4 ))
      if   [ "$TOK" -ge 1000000 ]; then LIMITS="$LIMITS ⇣$(( TOK / 1000000 ))M tok"
      elif [ "$TOK" -ge 1000 ];    then LIMITS="$LIMITS ⇣$(( TOK / 1000 ))k tok"
      elif [ "$TOK" -gt 0 ];       then LIMITS="$LIMITS ⇣${TOK} tok"; fi
    fi
  fi
fi

# Keep the limits and savings outside the badge.
if [ -n "${NO_COLOR:-}" ]; then
  printf '[PURITANICAL]%s' "$LIMITS"
else
  printf '\033[38;2;229;228;226;48;2;102;2;60m[PURITANICAL]\033[0m%s' "$LIMITS"
fi
