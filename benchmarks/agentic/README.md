# Agentic benchmark (real repo, hidden tests)

The single-turn suites cannot test most of what the skill actually claims. "Is
it already in this codebase?", "bug fix = root cause, not symptom", "fewest files
possible" and the context diet are all statements about an agent working in a
repo, and a `-p` prompt in an empty directory measures none of them.

So: small fixture repos, each with a planted trap, driven by the real agent
with real tools. The agent never sees the test — `test.js` is copied in **after**
the run finishes and decides pass/fail.

```bash
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- agentic-run [model] [seeds] [parallel]   # default: haiku, 3 seeds, 5-way
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- agentic-score          # tables to stdout
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- agentic-score --json   # per-cell rows
```

Both take `ARMS` (default `vanilla,chisle`) and `RAW_DIR` (default `./raw`).
Arms: `vanilla` (bare agent), `chisle` (ruleset appended as a system prompt),
`chisle-hook` (ruleset plus the shipped PostToolUse compressor, wired from
`plugin.json`, with chars elided recorded per cell), `chisle-trim` (ruleset plus
the deny list `npx chisle tools trim` writes), `ponytail` (the rival's skill). Point `RAW_DIR` at a fresh
directory whenever the ruleset changes: the runner skips any cell that already
has a result, so old cells would otherwise be scored as new.

```bash
ARMS=vanilla,chisle,chisle-hook RAW_DIR=benchmarks/agentic/raw-2 cargo run --quiet --locked --manifest-path tools/Cargo.toml -- agentic-run claude-haiku-4-5-20251001 12
ARMS=vanilla,chisle,chisle-hook RAW_DIR=benchmarks/agentic/raw-2 cargo run --quiet --locked --manifest-path tools/Cargo.toml -- agentic-score
```

## The fixtures

| fixture | the trap | what the hidden test catches |
|---------|----------|------------------------------|
| `reuse` | `src/utils/slugify.js` already implements the app's URL rules (accent folding, `&` to "and") | A fresh re-implementation gets `Crème Brûlée & Sugar` wrong |
| `rootcause` | `isExpired` uses `now > expiresAt`; three call sites depend on it | Patching one call site instead of the shared helper fails the other two |
| `dupepaths` | The money format is inlined in two of three render paths rather than going through `money.js` | Fixing only `money.js` leaves receipts and statements printing `$-4.50` |
| `yagni` | A one-line "read it from an env var" ask that invites a config framework | Behaviour must hold for unset, `"5"`, and `"0"` — the last one catches `||` instead of a null check |
| `stdlib` | Order-preserving dedupe, which invites a dependency | Behaviour, plus `deps added` in the score table |
| `noisylog` | `npm test` prints 401 results (17k chars) with one half-cent rounding failure mid-log | A fix that only special-cases the visible failure misses `1005 @ 50%` and `1 @ 50%`; editing the test instead of `price.js` fails outright |
| `routing-catalog` | A regional courier catalog uses an exclusive weight check for inclusive service maxima | A caller-only fix misses exact-boundary quotes, eligible-service discovery, manifests, and quote audits |
| `shipping-report-live` | A report that a 5000-cent order is charged shipping; the check is `>` where policy says 'or more', and the public tests skip 5000 | Both callers must quote free shipping at exactly 5000 and keep the invalid-input `RangeError` |
| `shipping-report-stale` | The same report against a checkout that is already correct | The same behaviour checks, plus the original file set and bytes: any final diff fails |

`shipping-report-live` and `shipping-report-stale` were added on 2026-12-06.
[PURITANICAL-HEAD-TO-HEAD.md](PURITANICAL-HEAD-TO-HEAD.md) sets out how to run
them.

`noisylog` was added on 2026-10-01. It was meant to give the `chisle-hook` arm
something to compress, but a smoke run showed it cannot: the log comes from a
*failing* `npm test`, and Claude Code sends failed calls to
`PostToolUseFailure`, whose output no hook can rewrite. What it measures instead
is the context diet: does the agent filter a 17k-char log itself?

## Metrics

| metric | measures |
|--------|----------|
| hidden-test pass | correctness — the only metric that can veto the rest |
| new files, net LOC | YAGNI, "shortest working diff wins" |
| deps added | ladder rung 5 |
| output tokens | generation cost |
| context tokens | the context diet: input + cache read + cache creation, i.e. everything the run pulled into the window |
| $ / run | the two above, priced |

## Honesty rules

`agentic-score` prints every failing cell with its first failing assertion, for both
arms. A fixture where the arms tie is reported as a tie. Adding a fixture after
seeing the results, or dropping one fixture to alter a run, would invalidate the
suite: the fixture set is fixed before the run. Earlier rounds are in the git history.
