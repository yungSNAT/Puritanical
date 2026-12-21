# Contributing

Small focused PRs beat big rewrites. Puritanical is a small package. Keep it that way.

## What lives where

| File | Purpose |
|------|---------|
| `skills/puritanical/SKILL.md` | **Behaviour source.** All rules and examples. The activate hook reads it at runtime. |
| `tools/src/rules.rs` | Condensed mirror of the skill for the 7 static-rule agents (OpenCode reuses `AGENTS.md` + `skills/` directly; no generated copy). **Editing SKILL.md alone does not propagate here**, so update the `BODY` too, then regenerate. |
| `hooks/puritanical-activate.js` | SessionStart: reads SKILL.md, writes flag, emits rules |
| `hooks/puritanical-mode-tracker.js` | UserPromptSubmit: `/puritanical` commands, NL detection, per-turn reinforcement |
| `hooks/puritanical-compress-output.js` | PostToolUse: input-side compression (scrub / elide / dedup tiers, savings ledger) |
| `hooks/puritanical-config.js` | Shared flag read/write, mode resolution. Security-sensitive, so test changes carefully. |
| `hooks/puritanical-mode.js` | Shared natural-language mode-directive parser. |
| `pi-extension/index.js` | Pi lifecycle, command, status, and `tool_result` adapter; reuses hook core. |
| `hooks/puritanical-statusline.sh` / `.ps1` | Statusline badge: mode + measured input-side savings |
| `bin/install.js` + `bin/lib/` | Multi-agent installer (`agents.js`, `claude.js`, `uninstall.js`), JSONC-safe settings merge (`settings.js`) |
| `bin/lib/agents.js` + `bin/lib/fence.js` (opencode/hermes paths) | Fenced global ruleset + verbatim skill copies; `PURITANICAL_HOME` redirects home in tests |

## What to edit

**Changing behaviour** → `skills/puritanical/SKILL.md`, **and** the condensed `BODY` in `tools/src/rules.rs`, then `npm run build:rules`. CI checks the copies are in sync with the generator (not with SKILL.md; the mirror is manual, by design).

**Input-side compression** → shared transforms in `hooks/puritanical-compress-output.js`, harness shape/lifecycle in `pi-extension/index.js`. Correctness invariants: allowlist only (never Read/Edit/Write), preserve Pi result metadata, salvage error lines, skip same-turn Pi dedup, keep every tier kill-switchable, never break the tool pipeline.

**Natural language triggers** → `hooks/puritanical-mode.js`; both harnesses consume it.

**Security-sensitive paths** → `hooks/puritanical-config.js` (`safeWriteFlag`, `readFlag`). Symlink-safe, `O_NOFOLLOW`, size-capped. Don't simplify them.

## Rebuild the Wasm hook

From the repository root on Linux, build the Rust crate in `core/` and compare its output with the committed hook. The toolchain file in `core/` pins Rust and the Wasm target.

```sh
cd core
rustup toolchain install
cargo build --release --locked --target wasm32-unknown-unknown
cmp target/wasm32-unknown-unknown/release/puritanical_core.wasm ../hooks/puritanical-core.wasm
```

A silent comparison with exit code 0 means the files match byte for byte. [Rust CI](.github/workflows/rust.yml) checks this on Linux. Builds on other operating systems can produce different bytes.

## Tests

```bash
npm test                 # node --test tests/*.js
cd tools && cargo test   # generators and benchmark analysis
```

`tools/` is a Rust crate (`puritanical-tools`) that writes and checks the generated files (rule copies, charts, README art) and runs the benchmark analysis. It needs a Rust toolchain; `tools/rust-toolchain.toml` pins the version CI uses.

`.gitattributes` checks the generated files out with LF endings. A Windows clone made before that keeps CRLF copies, which fail `--check`: commit or stash your work, then check them out again with `git rm -r --cached -q . && git reset --hard`.

Add a test for any hook logic change. Compressor changes go in `tests/test_compress.js`.

## Benchmarks

Numbers in README/docs come from committed raw data. Nothing lands without receipts:

```bash
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- live [model] [fresh-raw-dir]  # Claude live run
HARNESS=pi cargo run --quiet --locked --manifest-path tools/Cargo.toml -- live [model] [fresh-raw-dir]  # Pi live run
RAW_DIR=<dir> cargo run --quiet --locked --manifest-path tools/Cargo.toml -- aggregate   # tables
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- replay [claude|pi] [session-dir]   # input replay
```

## PR checklist

See [.github/PULL_REQUEST_TEMPLATE.md](.github/PULL_REQUEST_TEMPLATE.md).

## Releases

Pushing a `v*` tag runs `.github/workflows/publish.yml`, which reruns the Node suite and the generated-file checks on the tagged commit, builds `puritanical-tools` for 4 targets, creates a GitHub release with generated notes, the binaries and `SHA256SUMS`, records a build provenance attestation for each binary, and publishes `@yungsnat/puritanical` to npm via OIDC trusted publishing; nothing is published to crates.io.

Because npm requires an existing package before Trusted Publishing can be configured, the first publish of `@yungsnat/puritanical` must run interactively (`npm publish --access public` with 2FA), followed by configuring Trusted Publishing on npmjs.com (`yungSNAT` / `Puritanical` / `publish.yml`, blank environment, allow `npm publish`) and disallowing tokens (**Require two-factor authentication and disallow tokens**), then bumping to a fresh version before pushing the first automated OIDC `v*` tag (after confirming registry existence, publisher setup and free version).

## Reporting bugs

Open an issue. Include: what you typed, what puritanical did, what you expected.
