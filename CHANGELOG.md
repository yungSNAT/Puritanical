# Changelog

<!-- markdownlint-configure-file { "MD024": { "siblings_only": true } } -->

All notable changes to Puritanical (formerly Chisle) are documented here.
Format loosely follows [Keep a Changelog](https://keepachangelog.com/).

## [4.5.5] - 2026-12-26

### Changed behaviour

- `puritanical-tools prune` now snapshots ignored non-build files around each check command, detecting and undoing edits or deletions whilst bounding journal snapshots (owner-only `0700`/`0600` Unix modes, `CACHEDIR.TAG` and ancestor exclusions, 1 MiB file / 16 MiB total caps and non-blocking FIFO/socket guards) (#169).
- `puritanical-tools prune` journals and restores directory and file symlinks safely on Windows whilst refusing ambiguous symlink swaps before touching disk (#168).
- `puritanical-tools` MCP `read_file` enforces the configured open timeout on Windows rather than hanging on non-regular paths (#167).
- The Git status output filter in `puritanical-core` indexes paths with `BTreeMap` without changing row order (#170).

### Changed

- The `puritanical-tools` crate and release binaries are version 1.5.5. The Wasm core crate is 4.5.5; the committed Wasm file is unchanged by the version bump.
- Pull-request CI scopes `core` crate and macOS `tools` runs by changed paths (#166) and disables unused external review app auto-triggers (#171).

## [4.5.4] - 2026-12-26

### Changed behaviour

- The wrapped command runner streams stdout and stderr with a 4 MiB capture limit in both Node and `puritanical-tools`, spilling a bounded 4 MiB prefix once and streaming larger outputs in constant memory whilst preserving 64 KiB head and tail windows, up to 12 salvaged error-like lines and the child exit status. `guardedPrograms` in JS now fails closed on unreadable, oversized or malformed settings files and checks canonical ancestor directories to match Rust (#163).
- The stdio MCP proxy applies the 16 MiB pending-line cap to server responses as well as host requests, streaming oversized lines untouched with single-listener drain backpressure, and splices compressed `content[].text` string spans directly into the raw response line with lossless JSON-RPC ID keying so `structuredContent`, `_meta`, IDs, integers above `2^53`, floats, duplicate keys and whitespace outside the rewritten text remain byte-identical (#164).
- Spill recovery files are bounded by age, total size and session end across Claude Code, Copilot CLI, OpenCode, Pi and `puritanical-tools` (#153).
- JSONC trailing-comma stripping leaves string values intact, atomic config writes preserve symlinked dotfiles targets and Codex uninstall no longer reports success or rewrites the file on an unclosed fence marker (#150).
- `puritanical-tools` MCP path containment verifies hard-linked and BSD paths via an `O_NOFOLLOW` walk (#159, #162), `puritanical-tools prune` strips HFS+ ignorable characters before `.git` path checks (#156) and runs Windows check commands inside a job object (#158), and `puritanical-tools bench` resolves Windows `.cmd` and `.bat` shims on child `PATH` (#161).
- `puritanical-statusline.sh` uses pure Bash builtins without spawning external commands (#154), and `lineSplitter` and Rust empty-`Err` scanning run in linear time (#149).

### Changed

- The `puritanical-tools` crate and release binaries are version 1.5.4. The Wasm core crate is 4.5.4; the committed Wasm file is unchanged by the version bump.
- Release builds generate, validate and attest a repository source-tree SPDX JSON SBOM alongside `SHA256SUMS` (#163).
- Updated README badges (#148, #155), benchmark documentation (#152), dynamic mutation sharding (#151), SonarCloud workflow pin (#157) and shared JS test sandbox helpers (#160).

## [4.5.3] - 2026-12-23

### Changed behaviour

- `install.ps1` keeps its flags when it runs outside a clone. npm's `npx.ps1` dropped them, so `--dry-run` or `--only` ran a full install instead (#144).
- `install.sh` and `install.ps1` install the published npm release rather than the development branch. A local clone still runs its own installer (#144).
- Upgrading refreshes the matcher of a standalone compressor hook, and installer and status line colours respect `NO_COLOR` (#144).
- In Claude Code and Copilot CLI, a subagent's, partial or structured result no longer counts as a repeat. There and in OpenCode, a result over the size limit is never replaced by a repeat marker, so a repeated cut keeps its `Full output` path (#142).
- Claude Code forgets earlier results when a session is compacted, cleared or resumed (#142).
- Log lines that start with a clock time are no longer read as search rows, and a path such as `src/error.rs` heading a long search result no longer uses one of the 12 error places. The marker says when recovery reaches that limit (#142).
- `puritanical-tools prune --apply` puts its edits back when the final write fails, names the build that rejected a cut and limits how long its repeat builds may run (#143).
- `puritanical-tools replay` applies the hook's own tool list and PowerShell command checks (#135).

### Changed

- The `puritanical-tools` crate and release binaries are version 1.5.3. The Wasm core crate is 4.5.3.
- Packing on Windows keeps the installer's shebang (#144).
- README panels, logo and badges use the project palette (#137, #138).

## [4.5.2] - 2026-12-22

### Changed behaviour

- Tool-output compression passes through response objects whose known text fields (`stdout`, `output`, `content`, `text`, `result`) are all empty rather than serialising unrelated fields, whilst still compressing non-empty `stderr` when `stdout` is empty (#128).
- The PowerShell command-filter guard now refuses statements opening with a redirection (`2>&1 git status`, `>out.txt git status`, `1>`, `*>`) so PowerShell statements are never sent to the Bash classifier when the shells parse them differently; trailing redirections (`git status 2>&1`) stay filtered (#130).
- When a stopped `puritanical-tools prune` run sees a non-UTF-8 path alongside recorded files, its rollback message now says `` `prune undo` puts back the recorded files `` rather than claiming it restores the unrecorded non-UTF-8 path (#130).

### Changed

- The `puritanical-tools` crate and release binaries are version 1.5.2. The Wasm core crate is 4.5.2; the committed Wasm file is unchanged by the version bump.
- Added installer CLI tests for pre-4.0.0 migration outside `--dry-run` and `PURITANICAL_BIN` validation before modifying settings (#127), runner-prefix security notes in `INSTALL.md` (#128), per-producer/branch concurrency cancellation in `sonar.yml` (#129), TAP `# SKIP`/`# TODO` regression tests and `docs/prune.md` / `README.md` clarifications (#130).

## [4.5.1] - 2026-12-21

### Changed behaviour

- Uninstalling preserves the indentation, line endings and presence or absence of a final newline in `settings.json` (#120).
- In Codex and OpenCode `AGENTS.md` files, new installs append the block with one newline. Removing that block from the end restores the original line breaks. Where older installs made 0, 1 or 2 final newlines indistinguishable, uninstall keeps 1 (#120).
- Filtered grep output keeps file headings that contain spaces or colons, such as `C:\error logs`, with their first match, and a diagnostic line such as `error: opening src/a.rs` no longer takes the next match from its file (#121).
- Shell commands containing `$'` quoting are left unfiltered, so an ordinary pattern such as `git log --grep='fix$'` also keeps its full output. `cd \-` is treated like `cd -` (#121).
- On file systems with a 255-byte name limit, `puritanical-tools prune` can now edit and restore files with names from 233 to 255 bytes. `undo` leaves existing files and links alone even when their names resemble its temporary files (#119).

### Changed

- The `puritanical-tools` crate and release binaries are version 1.5.1. The Wasm core crate is 4.5.1. The committed Wasm file includes the filter fixes and is unchanged by the version bump.
- CI mutation tests the Rust lines each pull request changes (#122).

## [4.5.0] - 2026-12-20

### Added

- `puritanical-tools prune --score` ends a dry run, or an `--apply` run that tries cuts, with one line summing the lines and files it would cut or did cut (#116).
- The installer's `--stats` report and `docs/usage.md` now state that counted trims happen before text is first sent, so they cannot invalidate a cached prompt prefix; a new test checks this for every writer of the ledger (#117).
- A `cases/` suite of 10 invented bad and good changes, each checked in CI (#112).

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.5.0; the Wasm core crate is 4.5.0 and its source is unchanged since 4.4.1.
- Updated CI and the README: a cargo-fuzz target for the core crate (#110, #111), SonarCloud exclusions for the `cases/` suite and a pinned import-coverage workflow (#113, #114, #115), and OpenSSF Best Practices and Scorecard badges (#109, #110).

## [4.4.1] - 2026-12-18

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.4.1; the Wasm core crate is 4.4.1. The committed Wasm file reflects the filter fixes below and is unchanged by the version bump.
- Refreshed `windows-sys` to 0.101 (#101), Rust lockfile dependencies, the Codacy CLI and pinned GitHub Actions (#100).
- Updated CI and maintainer tests: added measured SonarCloud coverage verification (#105), restricted automated PR reviews to ready pull requests (#102), switched the pinned lockfile audit to the runner's `cargo +stable` (#103) and isolated checks for unavailable tools from the Windows search path (#104).

### Fixed

- Kept shipped Windows PowerShell scripts (`install.ps1` and `hooks/puritanical-statusline.ps1`) pure ASCII so Windows PowerShell 5.1 reads them cleanly without a UTF-8 BOM (#106).
- `bin/install.js --dry-run` now reports existing project rule files as skipped when `--force` is absent instead of printing `would write` (#107).
- The Rust Git log filter keeps breaking changes and issue references such as `BREAKING CHANGE: remove legacy flags` and `Refs #9` beyond the body limit, within the existing 12-trailer cap, and the test filter retains custom Node TODO reasons and nested Go test directives (#99).
- New `mcp wrap` configurations launch the proxy with the installer's absolute Node path, so desktop hosts can start it without Node on their search path, and Windows documentation lists `%APPDATA%\puritanical\config.json` as the default config path (#99).

## [4.4.0] - 2026-12-15

### Added

- Native Rust hot-path hook commands (`puritanical-tools hook compress-output` and `puritanical-tools hook run`, including `--antigravity` and wrapped `--` execution) with shared config, symlink-safe and reparse-point-safe I/O and byte-for-byte differential parity against the JavaScript hooks (#96).
- Cross-platform opt-in native hook wiring in the installer via `PURITANICAL_BIN` (with optional descriptor-bound `PURITANICAL_BIN_SHA256` verification, owner/permission/ACL and reparse-point checks across Linux, macOS and Windows, thin JavaScript fallback without retry and clean uninstall or `--force` rollback) plus porting notes in `PORTING.md` (#97).
- Fail-closed docs-only workflow gate for `test` and `Rust` CI workflows (#95), and `deps.rs` plus npm badges in `README.md` (#94).

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.4.0; the Wasm core crate is 4.4.0.

## [4.3.0] - 2026-12-15

### Added

- Deterministic diff guard (`hooks/puritanical-test-guard.js`) that flags test-sabotage regressions in unified diffs, including deleted assertions, skipped or disabled tests (`.skip`, `xit`, `#[ignore]`) and swallowed errors (#92).

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.3.0; the Wasm core crate is 4.3.0.

## [4.2.2] - 2026-12-14

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.2.2; the Wasm core crate is 4.2.2.

### Fixed

- A passing TAP test's `---` block is dropped only when it is indented deeper than its test line, as TAP writes it. With a `---` at the test's own depth, any other output before a later `...` at that depth was dropped with the block, which could hide a crash message. Such a block is now kept whole.
- A line marked `# SKIP` or `# TODO` is no longer treated as a passing line. A long run of them is not collapsed to 3 lines and a count labelled as passing or progress lines, and a `✔` or `PASS` line that carries one is no longer dropped from a test run. A very long output can still be cut in the middle, with a marker saying how many lines were left out.

## [4.2.1] - 2026-12-14

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.2.1; the Wasm core crate is 4.2.1. The committed Wasm file changes with the filter fixes below, not with the version bump.
- `serde_json` in the `puritanical-tools` lockfile is 1.0.157 or later, which clears RUSTSEC-2026-0649 and RUSTSEC-2026-0650.
- `core/src/abi.rs` is now compiled under `#[cfg(test)]` as well as `wasm32`, so host `cargo llvm-cov` runs measure its line coverage alongside the rest of `puritanical-core`.

### Fixed

- The opt-in dependency guard (`PURITANICAL_GUARD_DEPS=1`) now checks commands run through Claude Code's PowerShell tool as well as Bash, and runs on Windows. It used to cover Bash on POSIX only. Command wrapping is still limited to Bash on POSIX.
- `bin/install.js --dry-run` now prints `would install:` instead of `installed:` in the summary line when reporting agents it would install.
- A passing TAP test whose `---` block was cut short no longer takes the following lines with it. The filter used to drop everything up to the next `...`, which could belong to a later test and hide its failure. It now drops a diagnostics block only when that block closes at its own indentation before another test line, and keeps the rest. A block opened with an unindented `---` can still lose a line that precedes a stray `...`.
- The test filter no longer drops TAP lines marked `# SKIP` or `# TODO`, or their diagnostics, as passes. A long run of similar lines can still be collapsed with a count.
- Output from `git diff`, `git show` and `git log` is left as it was when it holds a carriage return, and a patch that ends in empty context lines keeps them. A patch's context lines that read like `--stat` lines are no longer rewritten. The scrubber now recognises the hunk header of a combined diff with any number of parents (`@@@@ -` and longer) and one drawn after a `--graph` prefix, so it no longer collapses lines inside either.
- Filtering `go test -v` output is no longer quadratic in the number of tests: 20,000 passing tests took between 1.6 and 6 seconds in the shipped Wasm on 2 machines and now take under 0.1 seconds, with the same output.

## [4.2.0] - 2026-12-06

### Added

- Antigravity now gets command-output filtering. `--only antigravity` adds a `PreToolUse` hook on `run_command` to `~/.gemini/config/hooks.json`, in its own `puritanical` group beside the user's other hooks, and copies the wrapper to `~/.gemini/config/puritanical-hooks/`. The rewrite is opt-in: only with its own `PURITANICAL_ANTIGRAVITY_WRAP=1` set, and only in Antigravity CLI sessions, recognised by the payload's `transcriptPath` under `~/.gemini/antigravity-cli/`, does the hook run test, build and install commands through `hooks/puritanical-run.js`, as Claude Code's `Bash` pre-hook does. Claude Code's `PURITANICAL_COMPRESS_WRAP=1` does not turn it on, no old `CHISLE_*` name does, and `toolPermission` does not. The hook reads deny and ask rules only from `~/.gemini/antigravity-cli/settings.json` (the Global scope of `/permissions`), not the Project or Shared scopes or a remote agent session's remote settings, and Antigravity may check a rule against the rewritten command line, so a rule the hook cannot read may no longer match a wrapped command: a user who relies on such rules should not set the variable. It leaves alone any command segment holding a literal word of a deny or ask `command(...)` or `unsandboxed(...)` rule it reads (a program name reached through a variable expansion behind `env` or `npx`, such as `env ${Y}\pytest`, is still wrapped), and while such a rule exists any segment whose program or leading assignment holds a quote or a backslash; it wraps nothing under a `*` or `regex:` rule, a rule that is not a documented `action(target)` form, a rule it cannot read, or a settings file that is there but cannot be read, leaves daemon commands alone, answers `allow` so Antigravity's own permission policy still decides, and passes any payload it does not recognise through unchanged. Antigravity app and IDE sessions get the rule file only: there the hook always answers a plain `allow`, with or without `PURITANICAL_ANTIGRAVITY_WRAP=1`, because their permission rules live where the hook cannot read them. Savings go to `~/.gemini/config` (`--stats --only antigravity`). `--uninstall --only antigravity` removes the group, the copy and its state, and deletes `hooks.json` only when nothing else is left in it; a `puritanical` group that does not run the copied wrapper, or a `hooks.json` it cannot read, is left alone, and one that does is updated or removed whatever its shape. The hook needs `node` on the PATH Antigravity gives its hooks. Not on Windows. Both command wrappers, Claude Code's included, now split a command and a deny or ask rule into words at shell operators such as `|`, `;` and `>` as well as at whitespace, with quotes and backslashes dropped, so `pytest|tail -5` is no longer wrapped under a `Bash(pytest:*)` rule. Neither wraps a command holding `$'...'` quoting, a segment whose leading assignment a deny or ask rule names, or, while any such rule exists, a segment whose program or leading assignment holds a quote or a backslash. The approach follows the upstream project's Antigravity hook.
- 2 paired agentic fixtures with the same task text: `shipping-report-live`, where a reported boundary defect is real, and `shipping-report-stale`, where the checkout is already correct and any final diff fails. They are new and unscored. `benchmarks/agentic/PURITANICAL-HEAD-TO-HEAD.md` sets out a rules-only comparison against the upstream project; it publishes a method and no results.

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.2.0; the Wasm core crate is 4.2.0. The committed Wasm file is unchanged by the version bump.
- A reported defect now needs evidence before an edit: check the promised behaviour for the reported case and one neighbour, change nothing when both already hold, say what stays unverified when a check cannot run, and otherwise fix the earliest shared point that breaks the contract. The rule is in `SKILL.md`, `AGENTS.md`, `GEMINI.md` and the 6 generated rule files.
- CI now measures the Wasm core crate's line coverage on Linux, sends it to Codecov beside the tools crate's, and fails the core job if any measured core line goes unrun by its tests. `core/src/abi.rs`, the Wasm entry points, compiles only for `wasm32` and is not measured.
- The benchmark runners are now `puritanical-tools` commands: `quality-grade` (was `benchmarks/quality/grade.js`), `quality-run` (`benchmarks/quality/run.js`), `agentic-run` (`benchmarks/agentic/run.js`), `ablation` (`benchmarks/run-ablation.js`) and `live` (`benchmarks/run-live.sh`; `npm run bench` calls it). Arguments and environment variables are unchanged, and re-grading the committed quality transcripts gives identical output. `benchmarks/quality/grade-cell.js` still runs each code answer inside bubblewrap. `benchmarks/stats.js` is gone; the Rust statistics were already its replacement.

### Fixed

- Claude Code's PowerShell tool output is now compressed as Bash output is. On Windows, Claude Code runs shell commands through its PowerShell tool, which the `PostToolUse` matcher and the hook's allowlist did not name, so `git status`, test runs and other output went through whole. A PowerShell command takes the Bash command filters only when it is a single line of plain ASCII text with none of the forms PowerShell reads differently: comments, backticks, `@`, parentheses, braces, commas, `<`, `\"`, `--%`, a lone `&` or `|`, a `NAME=value` or runner prefix, or `ls` (an alias of `Get-ChildItem`). Any other command keeps its output unfiltered, though large output is still elided. Copilot CLI and Pi apply the same rule to their `powershell` tools. Standalone hooks wired before this change keep the old matcher until removed with `--uninstall` and installed again.
- The install command works on npm 12, which refuses to fetch a package from git by default (`EALLOWGIT`). Every documented command, the installer's and hooks' messages, the `install.sh` and `install.ps1` shims and the README art now use `npx --allow-git=root github:yungSNAT/Puritanical`, which allows git for that package only; npm 8 to 11 run it as before. A test fails if any of them drops the flag.
- A character or JSON cut no longer returns more text than it was given. For an output just over the limit, the marker could make the cut longer; such an output is now left as it is.
- Elided grep output reads a grouped path that starts with a number and `-` or `:`, such as `123-file`, as a path after the blank line `rg --heading` prints between files, or as the output's first line when its number is no lower than the next row's. A first line that could be either leaves the output to the plain cut; elsewhere, such a name with no blank line before it reads as a row of the file above.
- Command filters no longer run over the output of more than one command. In a call such as `git status && cat m.py`, the filter chosen for `git status` also ran over `cat`'s lines and dropped its blank lines, and in `git log -3 && git show HEAD:m.py` the log filter dropped the file's. Filters that read across lines also read 2 outputs as one: in `git log -1 && git show HEAD` the shown commit's body was cut to 3 lines, and in `go test -v ./... ; cargo test` a Go test that never reported hid cargo's failure. A call is now filtered only when exactly one command in it prints. `cd` (not `cd -`), `export NAME`, plain assignments, `true` and `:` print nothing and do not count, unless the call has a command substitution or a quoted `-`, or the command pipes into another; a silent command that prints after all, such as a failing `cd` or `cd` with `CDPATH` set, still reaches the filter, as do `time`'s timing lines. A chain with `$'it\'s'` quoting, such as `git log --grep=$'it\'s' -3; cat m.py`, or with `cd \-` is still filtered whilst another command prints. A lone `&` now separates commands as `&&`, `||`, `;` and a newline do, and a backslash at the end of a line continues the command unless the line has a `#`. A call is left unfiltered when it has a backslash before a quote outside quotes, or a quote after a `#`, where a comment may start and the shell pairs no quote. Calls filtered before and now left whole include `git status && git diff`, `cargo build && cargo test`, `cargo test && cargo test --doc`, `git log -1 && git show HEAD`, `npm test && git log -3`, `source .venv/bin/activate && pytest`, `mkdir -p out && cargo build`, `set -e; npm test`, `git add -A && git status`, a call with a leading `# comment` line, and PowerShell calls with a `$env:NAME='value';` or `Set-Location app;` statement. The upstream project fixed the same defect in its own filters.
- Patches keep their blank context lines. `git log -p` over several commits dropped every whitespace-only line between commits, which included a patch's context line for an empty source line (a single space, or an empty line under git's `diff.suppressBlankEmpty`), so hunks no longer matched their `@@` counts; only an empty line before the next commit or at the end is dropped now, so others, such as the one between a `--stat` list and its patch, are kept. Output of `git diff`, `git show` and `git log` also no longer has a run of empty lines folded into one. The scrub tier, which runs on any output over 1,024 characters, kept undoing this: it stripped the space from blank context lines and folded runs of them. It now leaves alone any output with a hunk header (a line starting `@@ -` or `@@@ -`), whatever the command, apart from removing ANSI escapes, so it no longer strips trailing spaces, folds blank lines or collapses repeated or progress-like lines there. An empty context line at the very end of the output is still trimmed, and output over the elision limit still has its middle cut, with the full text saved, as any output does. Blank context lines can still be folded in a combined diff of 3 or more parents (hunk headers starting `@@@@ -`), where a hunk header does not start the line (`git log --graph -p`, `git range-diff`), and in a patch printed by a command that has its own test, progress or status filter. The upstream project fixed the space form in its own filters.
- `git show` takes the `git log` and `git diff` filters only when it prints a commit: with no argument, or with options and plain revisions such as `HEAD~1`, `main` or `v1.2..v1.3`. It is left unfiltered with `REV:PATH` (a file), `REV^{tree}`, a quoted argument, a variable, a command substitution or a bare hash such as `3f2a9c1`, which may name a blob, so a file holding lines shaped like `commit <hash>` or `diff --git a/` is no longer rewritten. `git show <hash>` loses its filters as a result.
- A test run that crashes keeps its crash output. In `go test -v`, a test that ran without reporting a result, as after `log.Fatal` or a timeout, lost every later line, including the error and the package's `FAIL` line, whenever any other line was left; its lines are now kept. A passing TAP test's `---` block that never closes with `...` no longer hides the rest of the output.
- `git log` over several commits keeps each commit's last 12 trailers (`Signed-off-by:`, `Co-authored-by:`, `Reviewed-by:` and other `Token: value` lines ending the message) after the 3 body lines it keeps; earlier trailers count as body lines, and the count of hidden lines covers the body only.

## [4.1.0] - 2026-12-06

### Added

- An opt-in guard that refuses a command naming a package to add or upgrade. With `PURITANICAL_GUARD_DEPS=1`, the `PreToolUse` hook (`hooks/puritanical-run.js`) denies a Bash command that names a package for `npm`, `pnpm`, `yarn` or `bun` add and install, `cargo add`, `pip install`, `uv add` or `go get`, and tells the agent to ask you. It cannot tell a new package from one already installed. `PURITANICAL_GUARD_DEPS_ALLOW=name,name` allows named packages and `PURITANICAL_GUARD_DEPS=0` turns the guard off. A bare `npm install`, a global install and a `--dry-run` pass; it is off by default, reads the command text only, and fails open if the hook errors. Not on Windows. INSTALL.md lists what it does not inspect.
- The README's Proof section says how the dependency guard is tested and how to rerun it. `puritanical-tools readme-art --check` now also fails if a `node --test` command there names a file that does not exist.

### Changed

- The `puritanical-tools` crate and the binaries attached to this release are version 1.1.0; the Wasm core crate is 4.1.0. The committed Wasm file is unchanged by the version bump.
- The input-axis replay is now `puritanical-tools replay [claude|pi] [dir]`, a Rust port of `benchmarks/replay-compress.js` that needs Rust 1.100 or later, not Node. It prints the same report for the same transcripts, apart from the differences listed in the module doc of `tools/src/replay.rs`. `benchmarks/replay-compress.js` and `benchmarks/replay-commands.js` (which nothing called) are removed, and `tests/test_replay.js` goes with them.

### Fixed

- Elision no longer drops the parts of a long output a reader needs to find their way back. An elided diff keeps every file header (`diff --git`, the `---` and `+++` pair, or the path line the git diff filter leaves) and every hunk header, and cuts only hunk lines; when headers would be more than half the cut lines, it elides as before. Elided grep output from 2 or more files (9 in 10 cut lines a `path:line:` match, a grouped row or its path) keeps the first line of each file, wherever its lines fall, with a `... +N more` count of its other lines under it, and the path again above rows that run on past the cut; it still keeps error-like lines, grep-shaped or not. Either shape keeps at most what 12 salvaged lines can fill (3,612 characters); past that the cut keeps error-like lines alone, as before. A salvaged error keeps the location line under it, such as rustc's `--> src/main.rs:4:5`, cut to 300 characters. Valid JSON that would be cut by characters keeps every key outside the cut items and the first and last items of each long array (up to 10 a side, as many as fit), with one string item counting what was cut, so the JSON part stays valid; an array is cut only where that item is shorter than what it replaces. OpenCode still cuts a single long line by characters. Each still names the spill file for the full output.
- The MCP `compress` tool no longer returns more text than the file holds. When its header and the compressed text would not be smaller, it returns the file's text as it is.
- On Unix, `puritanical-tools prune undo` restores files whose names contain a backslash. A file with the same name split across directories keeps its own contents.
- On Unix, prune reports names that are invalid UTF-8 as bytes and leaves those files out of the journal. Restore them manually.
- A 4.0.0 journal can record the wrong file for a path containing a backslash. If the current file matches neither the original nor the recorded result, undo refuses to change any file and keeps the journal for recovery.
- `puritanical-tools prune` no longer stops recording at the first journal write error. A failed write left every later path the check had changed unrecorded, and a failed entry could leave its number in the index for the next one. Prune now tries every path, names each one it could not record in the stop message, and a failed write leaves the index on disk as it was.
- `puritanical-tools prune`'s journal now has a crash-injection test: a failure at each write step of a run, and `undo` then finds either the earlier index or the complete new one and restores every listed file.
- On Unix, `puritanical-tools prune` now journals symbolic links, with calls that never follow them. A link a check makes is removed by `undo`, a tracked link the check removes or retargets comes back as the same link, and a tracked file or folder the check replaces with a link has the link removed and the original bytes put back beneath it, with no manual step. A submodule is still named and left as the check left it. Off Unix a link the check made or left is named in the stop message, not journalled: remove it before `prune undo`.
- `puritanical-tools prune --apply` no longer reports a trial killed for running past its limit (3 times the baseline run plus 60 s) as 'the check failed without it'. A trial that must recompile can pass that limit, which says nothing about its cut: the run now stops, names the limit and puts its edits back.
- `puritanical-tools prune` now reads a `cfg` after dropping its string literals, so a `)` in a feature name no longer ends the predicate early and hides a later `not(feature = "...")`.
- `puritanical-tools prune` no longer makes a package risky for an inert `#[default]` or `#![feature]`, and names the cause when it does: the macro call, derive, attribute, `#[path]` or item-level macro, with a glob import noted where it could shadow a standard name. A package is risky for any macro call, derive or glob import that is not standard or a clean local `macro_rules!`, not only for `#[path]` modules and attribute macros.
- `prune undo` no longer writes through a symbolic link it has just put back, and no longer stops on a folder the check made that is gone. A tracked link the check replaces with a folder is named in the stop message, and removing that folder lets `undo` restore the tree. A path part that Windows resolves to `.git` (a trailing dot or space, other case, or the short name `GIT~1`) is refused on every system.
- `puritanical-tools prune` no longer journals a symbolic link or submodule its check changes as if it were a file. `prune undo` put a deleted link back as a file holding the link's target, and refused a changed submodule as 'edited since'. Prune now reads each path's mode in Git: a link is journalled as its target on Unix (above), and a submodule is named in the stop message, where `undo` leaves it as the check left it.
- On Windows, `%VAR%` in the arguments of an MCP server wrapped by the proxy (or of an agent CLI the installer runs) is no longer expanded, and an argument holding a quote can no longer end its quoting and run a command. The proxy and installer now start an executable directly, with no shell, and only a `.cmd` or `.bat` shim goes through `cmd.exe`, with each argument quoted so that nothing is expanded or split. A shim given an argument with a line break now fails with exit 127 and says why, where it started with the rest of its arguments dropped; a bare command name that `PATH` does not hold is 'not found' rather than a file of that name in the current directory.
- `--update` no longer replaces a project rule file (such as `.clinerules/puritanical.md`) that you have edited. It replaces a file only when it matches a copy some release shipped, and otherwise keeps it and says so; `--update --force` replaces it.
- `puritanical-tools prune` no longer offers, as safe, an item that a bench, test, example or build script compiles through a `#[path]` module. Prune read the module trees of library and binary targets only, and none of its builds compiles a bench, so a file a bench reached by `#[path]` was cut on the library's report alone. Every target is now read; one prune cannot follow makes its own package's items risky, and those of every other package in the workspace, which it can reach by `#[path]` or `include!`.
- `puritanical-tools prune` no longer cuts a live `impl` block with a dead type or trait of the same name in a nested inline module. A dead `struct Guard` in `mod old` took the outer `impl Drop for Guard` with it, and the crate still compiled, so a check that did not observe the impl kept the cut.
- `puritanical-tools prune` no longer cuts a blanket `impl<T: Bound> Tr for T` with a dead `struct T` of the same module, whether either is spelt `r#T` or `T`: the block names its type parameter, not the type. Impl blocks now also go with a type or trait whose raw name (`r#Raw`) they spell plainly, or the reverse.
- `puritanical-tools prune --apply` no longer keeps a cut that breaks a build the check does not compile. An item whose only user is dead code behind a feature, or outside `cfg(test)` in a binary, was cut whenever `cargo test` passed, and `cargo check --all-features` or the production build then failed. Prune now reruns its 4 builds on the kept cuts and, if one fails, searches them again.

### Security

- `puritanical-tools mcp` now checks the file it opened, not only the path it checked: another local process could swap a symbolic link or junction into the path between the 2, leading the read outside the working root. On Linux, macOS and Windows the check takes the open file's own path from the system, so no swap gets through; the check is by path, so a folder mounted or a file hard-linked into the working root counts as inside it. On other Unix systems (the BSDs) it resolves the path again and compares device and inode, which a process swapping the link out and back in during that check can still pass.

## [4.0.0] - 2026-11-28

### Changed: Chisle is now Puritanical

- Every name the package installs changes. The Claude Code plugin is `puritanical@puritanical`; the skills and commands are `puritanical`, `puritanical-audit`, `puritanical-help` and `puritanical-review` (`/puritanical`, `/puritanical off`); hooks, state files (`.puritanical-*`), the config folder (`puritanical/`), rule files, the fenced-block markers (`<!-- puritanical-begin -->`), environment variables (`PURITANICAL_*`) and hook output (`PURITANICAL ACTIVE`) follow, as do the package and command name, `puritanical`. Nothing is published to npm, where `chisle` is upstream's name: install from this repository with `npx github:yungSNAT/Puritanical`.
- Upgrading: `--update` replaces a Chisle install. It removes the `chisle@chisle` plugin at user scope, and at local scope in the current project, then its marketplace; a copy at project scope, or one that fails to go, is reported with the command to run, and the marketplace stays. It also removes the old Gemini CLI extension and pi sources, standalone hooks, a status line that runs only the old badge script, old skills, the old Copilot CLI hook and OpenCode plugin, and project rule files identical to a released copy (an edited one moves aside to `<file>.chisle-bak`); it replaces the old fenced block rather than adding a second one; it moves the `.chisle-*` state (the savings ledger and the `tools trim` record among it) and the `chisle` config folder's settings to the new names; and it points MCP servers wrapped by the old proxy at the new one. The Claude Code hook and the pi extension move state and settings themselves at the next session.
- `CHISLE_*` variables still apply when the matching `PURITANICAL_*` one is unset; 'stop chisle', 'chisle mode' and `/chisle` still switch the mode. Because 'puritanical' is an everyday word, it switches the mode only in a whole instruction: `/puritanical`, 'puritanical mode', 'puritanical off', or 'activate' or 'stop puritanical' standing alone. `--uninstall` removes both sets of names, the marketplaces included.
- The update notice checks this fork's GitHub releases instead of npm, and points at `claude plugin update puritanical@puritanical` or `npx github:yungSNAT/Puritanical --update`.

### Added

- `puritanical-tools prune` removes dead Rust code from an existing repository: the items rustc reports as `dead_code` in the production and test builds, with default and all features, each cut whole from a `syn` parse together with its attributes, doc comments and, for a type or trait, its `impl` blocks. It is a dry run unless `--apply -- <check>` is given; then it keeps a cut only if the check exits 0 and its libtest passed count does not fall, splits a failing batch to find the cut at fault, and writes a journal before each first edit so `prune undo` restores every byte, after a crash as well. It refuses a dirty tree and a failing or count-less check (unless `--uncounted`); a check that changes files stops the run, and `prune undo` puts those files back too. Items behind other attributes, in files Git does not track, or in packages with platform `cfg`s, `not` around a feature, `#[path]` modules or `include!` need `--risky`. See [docs/prune.md](docs/prune.md).

### Security

- MCP tools whose names mark them as file or source readers (`read_file`, `get_file_contents`, `search_code`, and LSP-style hover, definition, reference and symbol tools) are no longer compressed by the Claude Code and Pi hooks. The check is by name, so a tool named otherwise is not covered. One name guard now covers those hooks, the MCP proxy, and tools named in `CHISLE_COMPRESS_TOOLS` for Copilot CLI and OpenCode, which can no longer re-enable them.
- Output containing a credential (PEM private key, JWT, AWS, GCP or Azure key, GitHub token, Authorization header) is no longer written to the spill folder; it is still elided, without the recovery path.

### Added

- Releases attach prebuilt `puritanical-tools` binaries for Linux (x86_64, arm64; static musl builds), Windows (x86_64) and macOS (Apple silicon), with `SHA256SUMS` and a build provenance attestation for each binary. A pull request that changes the release workflow or the crate's build inputs builds them without releasing. INSTALL.md gives the download and `cargo install --git` commands.
- `puritanical-tools report`: a Markdown report, and an SVG card with `--svg`, of measured figures only: each saved tool output's bytes before and after the compressor's generic tiers (run through `puritanical-core` with the hook's defaults), finding lines counted in `puritanical-audit` outputs before and after, and the savings ledger's characters and outputs. No token estimates. [Usage](docs/usage.md#before-and-after-report).
- `puritanical-tools mcp`: a stdio MCP server with read-only tools (`report`, `compress`, `audit_findings`, `audit_instructions`) for hosts without Puritanical's skills or hooks. Paths stay inside the directory it starts in. [Usage](docs/usage.md#mcp-server).

### Changed

- Prose rules: Laconic's plain prose rules replace Chisle's terse ones. The skill's prose section is now `## Prose: Laconic`: plain, complete, answer-first sentences in Australian English, with no preamble or recap, and with facts, caveats and exact literals kept. The rule copies, `AGENTS.md`, `GEMINI.md`, the fallback rulesets and the per-turn reminder follow, and none asks for fragments or dropped articles. If you copied `AGENTS.md` into a project before this change, copy it again: the pi extension still treats the old prose heading as the rules being present, so that project keeps the old rules until you do. `sections.prose: false` still drops the section and the reminder's prose clause. The audit skill judges prose by Laconic's rules. The package description no longer claims fewer tokens than comparable tools, and the benchmark pages note that their runs measured the old prose rules.
- The installer adds this fork, not upstream Chisle: the Claude Code marketplace, Gemini CLI extension and pi package come from yungSNAT/Puritanical, and the star prompt stars and follows it. Uninstall still removes the upstream sources earlier installs added.
- Licence: Ryan Duguid's code is now under Apache-2.0, with the attribution in `NOTICE`; code from Chisle stays under the MIT License, and earlier versions keep the licence they were released with. Manifests and SPDX lines say `Apache-2.0 AND MIT`.
- The generators and benchmark analysis are a Rust crate, `tools/` (`puritanical-tools`): rule copies, charts, site samples and README art, each with `--check`, plus `aggregate`, `pooled`, `answers`, `normalize-pi` and `agentic-score`. Their output matches the JavaScript they replace byte for byte; the npm scripts keep their names, and `check:readme-art` is new. CI checks the crate on Linux and Windows and adds its line coverage to Codecov. `pooled` seeds its bootstrap, so a rerun prints the same interval. `benchmarks/quality/grade.js` stays in JavaScript because it runs the models' code.
- CI runs the Node suite once on Node 22, with the 100% line-coverage floor, instead of again in a separate coverage workflow. That run installs bubblewrap and requires `tests/test_grade_sandbox.js`, which runs `benchmarks/quality/grade.js` on test answers under bubblewrap: a correct answer passes, an answer that escapes `vm` cannot read host files or environment, and one that ignores SIGTERM fails at its deadline.

### Removed

- Upstream leftovers: the Spanish, Korean, Simplified Chinese and Japanese READMEs with their README art and its generator, `TODO.md`, and `docs/releasing.md`, which described npm publishing this fork does not do. CONTRIBUTING.md now says how a release happens.

### Fixed

- `benchmarks/quality/grade.js`: a code answer that escaped `vm` could print a passing verdict and exit, and the grader recorded a pass. The sandbox now gets each case's arguments and reports only the outputs; `grade.js` holds the expected values and decides pass or fail outside it. `tests/test_grade_sandbox.js` adds answers that forge the old verdict or wrong outputs; both fail.

## [3.14.2] - 2026-11-19

Patch: the star prompt reports star and follow separately, and the site shows each agent's logo.

### Docs
- Site: the "Thirteen agents, one install" grid shows each agent's logo (LobeHub Icons, MIT, `site/public/logos/LICENSE`) in the page's text color, instead of two-letter tiles.

### Fixed
- Star prompt: a `y` reported "Couldn't use gh" even when the star went through. Star and follow are now separate calls with separate messages: gh's default login can star but lacks the `user:follow` scope, so a failed follow prints the scope hint and the link, and the repo owner is never asked to follow themselves.

## [3.14.1] - 2026-11-19

Patch: the star prompt defaults to "later", and the README, site and docs move to the full 3.14 benchmark run.

### Changed
- The installer's star prompt gains "later", now the default: `[y]es / [n]o / [L]ater`. Enter, `l` or an answer it can't read saves nothing and asks again at the next install or update; only an explicit `y` or `n` is saved.

### Docs
- Full benchmark suite re-run for 3.14 beside 3.13, caveman and ponytail (`docs/benchmarks.md`), raw cells committed, plus `ANSWERS.md` beside each side-by-side run with every prompt and every arm's verbatim answer (`benchmarks/answers.js`). Billed output on Haiku 4.5: Chisle 69%, caveman 69%, ponytail 80%; Chisle's answers are shortest (51%). Accuracy 156/156 for bare and Chisle. Agentic, 3.14 vs 3.13: context 88%, tool output read 80%.
- README, translations and site move to these numbers. The tagline now says "Shorter answers than caveman and ponytail": billed tokens tie with caveman in this run. New README chart for the input axis: terminal output Claude reads over 37 commands, caveman and ponytail 100%, RTK 84%, Chisle 28%. The filter card shows a failing run filtered by the wrapper.

## [3.14.0] - 2026-11-19

Minor: failed test and build runs filtered on Claude Code, and more RTK-style command filters (git, ls, wc, grep, go, cargo). The design follows [RTK](https://github.com/rtk-ai/rtk); no RTK code is used (see NOTICE).

### Added
- **Failed test and build runs get filtered on Claude Code.** Claude Code hands a failed command's output to `PostToolUseFailure`, which cannot rewrite it. A new `PreToolUse` hook (`hooks/chisle-run.js`) now runs test, build and install commands through a Node wrapper that filters stdout and stderr like the compression hook and keeps the exit status. It wraps only the matching segments of a command (`cd app && npm test` → `cd app && <wrapper> npm test`) and skips what it cannot parse safely: subshells, `$(...)`, background jobs, heredocs, watch mode, `sudo`. Claude Code checks permission rules against the rewritten command, so the wrapper runs only in `bypassPermissions` mode and never for a program named by a deny or ask `Bash(...)` rule. `CHISLE_COMPRESS_WRAP=1` enables it in every mode and `=0` turns it off. Not on Windows.
- **More command filters, following RTK's output shapes.** Long `git status` becomes the short `XY path` form. Default `git log` and `git show` get one header line per commit (10-char hash, subject, day, author without email; a shared author is named once). `git diff`, `git show` and `git log -p` headers shrink to one path line. `--stat` loses its bars and padding. `git branch -a` folds each remote onto one line. `ls -l` gives an octal mode (ACL/xattr mark kept), size and name, keeps `.` for the directory's own mode and names the owner unless it is you, `wc` drops padding, and `grep -rn`/`rg` print each path once. `cargo test` drops its banners, empty suites, zero counts and the repeated failure list. `go test -v` drops passing tests whole, header and log lines, so no log line ends up beside a failure it did not come from.

- The installer asks once, at the end of an interactive install or update, whether to star the repo and follow @JayPokale on GitHub (`[y/N]`), leading with the tokens Chisle has saved when its ledger has any. Default no; only `y` acts, through the user's own `gh` login (links printed without `gh`). The answer is saved as `starPrompt` in the Chisle config. Never asked in CI, on `--dry-run` or when piped.

### Changed
- Lossy where RTK is: with more than one commit, `git log` keeps 3 body lines per commit and counts the rest (`--stat` file lists are never cut, so a file never looks untouched); `git log` keeps the day but not the time or email; `ls -l` drops dates unless sorted with `-t`, and link counts.
- The `[chisle: hid N ...]` marker is gone. Like RTK, filtered output carries no footer; `| cat` still shows raw output.
- Command-filter wins count at any size. The 64-char minimum now applies only to the generic scrub and elide tiers.

### Benchmarks
- `benchmarks/replay-commands.js` gains 14 held-out commands, written before the new filters, and models the wrapper. Chars the model reads across 37 commands: Chisle 28% of raw, RTK 84%, both together 27%; held-out only: Chisle 31%, RTK 84%. Chisle's output is smaller on 31 commands, RTK's on 5 (by 4 to 11 chars, except `git log --stat`), and 1 ties. RTK is smaller where it drops information: `wc` without the directory, `ls` without `.`, a 7-char hash, and a `git log --stat` that lost three of five commit headers in RTK 0.42.4 (Chisle keeps every commit and every file).

### Docs
- RTK credited for the design of the command filters and the wrapper: NOTICE, the README footers, `docs/usage.md` and the site FAQ.
- README and translations gain an animated card for the command-aware filters (`filters` in `scripts/build-readme-art.js`): four real, successful runs, raw output against what Claude reads. The site gets the same numbers as a section after the live compressor demo, plus a filter row in Features, the Pipeline diagram and an FAQ entry on RTK.

## [3.13.0] - 2026-11-19

Minor: command-aware output filters, RTK-style, built into the compression hook, so no extra binary and any OS.

### Added
- Command-aware output filters (`hooks/chisle-command-filters.js`), RTK-style without a binary or command rewriting. When the shell command is known, the compression hook drops `git status` hints, `git push`/`pull`/`fetch`/`clone` progress, passing-test lines (pytest, jest, vitest, mocha, `node --test` spec and TAP, `go test`, `cargo test`) and install/download noise (npm, pnpm, pip, uv, cargo, go, docker), and compacts default `git log`. Runs at any output size, before the scrub and elide tiers, on Claude Code, Pi, Copilot CLI and OpenCode. Failures, errors and summaries always stay; a marker counts what was hidden. Output piped into anything but `head`/`tail` is untouched (`| cat` shows raw), as is output from `rtk`. `CHISLE_COMPRESS_FILTERS=0` turns it off. On this repo's own `npm test` the model now reads 502 chars instead of 18,604.
- Elided output now spills the raw original, not the scrubbed copy.

### Docs
- README rebuilt around animated, light/dark art generated by `scripts/build-readme-art.js` (banner, token race, trim demo, ladder, install and command terminals, support card), with translations in Spanish, Korean, Simplified Chinese and Japanese under `i18n/`. The prose inside the art is translated too (`assets/readme/<lang>/`); terminal output and code stay English.

## [3.12.1] - 2026-11-14

Patch: the Pi extension stops re-adding its rules every turn when a rules section is turned off, and Windows fixes from [@anhtahaylove](https://github.com/anhtahaylove).

### Fixed
- **Pi/OMP rules injected once with any `sections` config.** With `sections.code=false`, the extension no longer recognized its own rules in the system prompt and appended them again on every turn. It now also matches its `CHISLE ACTIVE` header plus `## Boundaries`, which the sections filter never drops. (#51)
- **`benchmarks/run-ablation.js` on Windows.** CRLF checkouts no longer crash the prompt parser. (#49)

### Tests
- The suite passes on Windows: symlink and file-mode checks skip only where the OS can't support them, and tests no longer read the developer's real config or `%APPDATA%`. (#50)

## [3.12.0] - 2026-11-13

Minor: native OpenCode v2 support, and `--update` now really updates the Claude Code plugin.

### Added
- **OpenCode v2 plugin compatibility.** The installer detects OpenCode's major version and installs an isolated `Plugin.define({ id, setup })` entrypoint for v2 while preserving the v1 plugin. V2 `shell` output uses the shared compressor, spill recovery, statistics, configuration, and safety exclusions. (#48, [@lextiz](https://github.com/lextiz))

### Fixed
- **`--update` updates the Claude Code plugin.** `npx chisle@latest --update` ran `claude plugin install`, which skips a plugin that is already installed, so Claude Code stayed on the previous release while the run reported success. When the plugin is present, `--update` and `--force` now run `claude plugin update chisle@chisle`. A regression test drives a fake `claude` CLI and checks the update path.

### Docs
- README, site and the benchmark chart label the current numbers as Chisle rather than Chisle 3.9.

## [3.11.1] - 2026-11-07

### Added
- **`npx chisle mcp wrap` covers Antigravity, Codex and GitHub Copilot in VS Code.** Antigravity: `~/.gemini/config/mcp_config.json`. Copilot: the VS Code user `mcp.json` (Code, Code Insiders, VSCodium), keyed `servers`. Codex: `~/.codex/config.toml` (honors `CODEX_HOME`); only the `command`/`args` lines of `[mcp_servers.<name>]` tables change, tables with non-string values are skipped, and the original stays in `config.toml.chisle-bak`. Every agent Chisle supports now gets MCP output compression or more.

### Fixed
- An empty MCP config file reads as "no servers" instead of "not strict JSON".
- Site: the top border of hovered ladder cards is no longer clipped.

## [3.11.0] - 2026-11-07

Minor: `npx chisle tools` trims skill descriptions as well as tool schemas; README and site show correctness up front.

### Added
- **`npx chisle tools` trims skill descriptions too.** Every request carries the skill listing, a description per skill. Skills the model never invoked in the window are set to `skillOverrides: "name-only"`, which keeps them listed and callable by name; your own overrides are never touched, and `tools restore` undoes exactly what trim set. Measured on a fresh session with the maintainer's config: 65 unused skills name-only took the base request from 24,185 to 23,248 tokens; projects that ship more skills save more.

### Docs
- README and site lead with correctness next to cost: 156/156 vs bare 154/156 on auto-graded maths and coding, 38/42 vs 36/42 on agentic hidden-test repos, both ties (p = 0.498, 0.738). The site's stats show 156/156 in place of the zero-dependencies tile, which the hero already states.

## [3.10.0] - 2026-11-07

Minor: `npx chisle tools` trims unused tool schemas, and the benchmarks start over from the 3.9 runs.

### Added
- **`npx chisle tools`: trim unused tool schemas.** Claude Code sends every loaded tool's schema on every request. The command reads your transcripts and reports each heavy tool's schema size against your own calls over the last 30 days; `tools trim` adds the unused non-core ones to `permissions.deny` (a whole-tool deny drops the schema: five denied tools took a base request from 24.2k to 20.5k tokens), `--also` adds rarely used ones you pick, and `tools restore` or uninstall removes exactly what it added. On the maintainer's 37 sessions: ~5.2k tokens per request, ~15.1k with `--also Artifact`, about 3% of total spend, roughly what the whole ruleset saves on output.
- Agentic runner: `chisle-trim` arm (Chisle plus the deny list `tools trim` writes). On the same 7 fixtures × 6 seeds it cut the base request from 22.0k to 18.9k tokens and cost per request by 10%; 36/42 passed vs 38/42 for Chisle 3.9 and 36/42 bare. The two lost passes are `yagni`'s planted `|| 3` trap, which the bare model hit on 3 of 6 seeds in the same run; no arm called a denied tool.

### Changed
- **Benchmarks reset to the November 2026 runs.** Earlier rounds (June–October, rulesets up to v3.8) and their raw cells are removed from the tree and stay in the git history. README, site and `docs/benchmarks.md` show only current results; the README chart (`assets/benchmark.svg`) is now billed tokens from the side-by-side run (caveman 87%, ponytail 90%, Chisle 3.8.1 75%, Chisle 3.9 71%), generated by `scripts/build-chart.js`.

### Docs
- Site: agents covered by `npx chisle mcp wrap` (Cursor, Windsurf, Cline, Kiro, Gemini) are badged "ruleset + MCP compression"; the compressor card lists JSON minify and passing-test collapse; FAQ and `docs/usage.md` cover the resume nudge and `npx chisle tools`.

## [3.9.0] - 2026-11-07

Minor: a leaner ruleset, a resume nudge for expired prompt caches, tighter tool-output compression, and re-measured benchmarks.

### Changed
- **Ruleset reworked around hidden reasoning.** Reasoning summaries showed where extra thinking went: restating the request, drafting code in thinking then writing it again, deliberating over an unstated stack. "Thinking is billed too" now names each and says to pick the common default in one line. Three code rules that invited deliberation are gone: ship-the-lazy-version-and-ask, `// chisle:` shortcut markers, and the mandatory runnable check. In one run beside v3.8.1, caveman and ponytail (Haiku 4.5, 25 prompts) Chisle 3.9 billed 71% of the bare model (3.8.1: 75%, caveman 87%, ponytail 90%) with answer lines at 45% (3.8.1: 55%); the gap to 3.8.1 is within noise. On Sonnet 5.5 it bills 57% (95% CI 50–64%) of the bare model. Per-agent copies, `AGENTS.md` and `GEMINI.md` carry the same thinking rule.

### Added
- **Resume nudge.** The prompt cache lives about an hour; after a longer break the next request re-writes the whole context. On the first prompt after a 60+ minute gap with 150k+ tokens of context, Claude Code shows one line suggesting `/compact` or `/clear`. Never blocks the prompt; the model never sees it. On the maintainer's 32 sessions such re-writes were 14% of spend, and compacting only at those breaks simulated to 52–56% of total spend.
- **Compressor: JSON minify and passing-test collapse.** Pretty-printed JSON loses whitespace outside strings (text-level, so big integer IDs survive); runs of 6+ passing-test or progress lines collapse to two, a count and the last, while any error-like line breaks the run. The `noisylog` fixture's test output drops from 16,108 to 1,026 chars with the failure intact.
- `benchmarks/run-ablation.js` runs any number of named rulesets in one session; `benchmarks/pooled.js` is the scorer behind the README tables.

### Fixed
- **Correctness grader:** code test arguments crossed the `vm` realm boundary, so a correct `deepEqual` with a plain-object check scored as wrong. The 2026-09-14 cells regrade to 156/156 for both arms; on Chisle 3.9 it is 156/156 vs bare 154/156.
- **Benchmark runners** no longer drop valid answers that mention "rate limiting" as usage-limit hits; `quality/run.js` and the agentic runner gain `RAW_DIR` / `CHISLE_SKILL`.

### Docs
- README, site and `docs/benchmarks.md` show the November runs; older Pi and example data are labelled with the ruleset that produced them.

## [3.8.1] - 2026-10-18

### Fixed
- **Claude plugin directory validation.** Removed `.gitattributes` (its `text=auto eol=lf` rule blocked validation; every file was already LF) and added author, homepage, repository and license to `plugin.json` (#46).

### Docs
- README's "What it compresses" table lists the OpenCode plugin, the Copilot CLI hook and `npx chisle mcp wrap`.

## [3.8.0] - 2026-10-16

Minor: Copilot CLI as a global agent, MCP output compression for any agent, and a ruleset that thinks less.

### Changed
- **Less hidden reasoning.** The "Thinking is billed too" rule now says to reason about the problem, never the wording: no drafting the answer in thinking, no checking it against the rules. On the default suite (Haiku 4.5, tools off, 21 cells) Chisle's billed output fell from 127% to 84% of a bare model and reasoning from 190% to 113%. `run-live.sh` gains `ARMS` and `CHISLE_SKILL` overrides for testing candidate rulesets.
- README and site lead with the results where Chisle is leanest; the full tables stay in `docs/benchmarks.md`.

### Added
- **Copilot CLI as a global agent.** `npx chisle --only copilot-cli` writes the ruleset into `~/.copilot/copilot-instructions.md` and registers the existing compressor as a user-level `postToolUse` hook (`~/.copilot/hooks/chisle.json`). Verified live on Copilot CLI 1.0.95: a 13.9k-char shell result reached the model at ~100 lines, mid-log error and exit-code tail intact. Copilot compression now follows `CHISLE_DEFAULT_MODE` / the shared config instead of being unconditionally on. `--stats --only copilot-cli` reads its ledger.
- **MCP output compression for any agent.** `npx chisle mcp wrap` routes stdio MCP servers in Cursor, Windsurf, Cline, Kiro, Gemini CLI, Qwen Code and Copilot CLI through `hooks/chisle-mcp-proxy.js`, which compresses oversized `tools/call` results with the shared core and forwards every other byte unchanged. Opt-in, strict-JSON only, backup on first write, never touches Claude Code; `mcp unwrap`, `mcp status`, and `--uninstall` reverse it. Verified live in Copilot CLI: 27,734 chars saved on one call, answer unchanged.

### Fixed
- **OpenCode install follows OpenCode's config root.** Install, detection, update, uninstall, plugin state and `--stats --only opencode` now resolve `OPENCODE_CONFIG_DIR`, then `$XDG_CONFIG_HOME/opencode`, then `~/.config/opencode`. Previously the installer always wrote `~/.config/opencode` while the plugin honored `XDG_CONFIG_HOME`. (#33)
- **Spill, dedup and stats writes are symlink-safe and atomic** for every agent sharing the compressor core. Subdirectories Chisle creates and the files it writes must not be links; a symlinked state root (e.g. dotfiles via GNU stow) is still accepted. (#33)
- **Error lines inside underscore codes survive compression.** `FATAL_MEMORY_PROBE: …`, `APP_ERROR_CODE: …` and `npm ERR! …` in an elided middle were dropped because `\b` treats `_` as a word character and finds no boundary after `ERR!`. Severity words now match on letter/digit boundaries; words like `fatalistic` or `terror` still don't. (#38)
- **`npm test` no longer uninstalls live integrations.** The standalone Claude test ran `--uninstall` without `--only claude` and with the real `PATH`, so it stripped OpenCode and other hosts and could run `claude plugin uninstall` on the real install. It is now scoped, with an empty `PATH` and a temporary `HOME`. (#39)
- **Benchmark headline withdrawn and re-measured.** `run-live.sh` never turned Claude Code's tools off, so in 14 of 26 prompts an arm tried `Write`/`Bash`, was denied and wrote the code again, double-counting it. It now passes `--tools "" --strict-mcp-config`. With tools off (2026-10-12, same prompts and versions) the three rulesets shorten answers by a similar amount (Chisle 56%, ponytail 58%, caveman 65%), Chisle and caveman tie on the bill (82%, 81%), and ponytail bills 127%. The "33% shorter and 24% cheaper, while caveman and ponytail make them longer" claim is gone from the README, docs and site. (#37)
- **ponytail in the agentic benchmark.** `benchmarks/agentic/run.js` gains a `ponytail` arm. On the six fixtures (6 seeds) ponytail passed 32/36 hidden tests against 28/36 for both vanilla and Chisle (p = 0.34, not separable from noise), at +14% cost per run. (#37)

### Docs
- **One benchmark chart.** README and site now chart only the Pi answer-length result (Chisle 37%, ponytail 49%, caveman 56% of a bare model). The re-run, Claude coding, June 20-task, per-task, by-size and by-kind charts are gone; their numbers stay as tables in README, `docs/benchmarks.md` and the site. `scripts/build-chart.js` now builds only `assets/benchmark-pi.svg`.
- Failed OpenCode Bash calls verified live on OpenCode 1.18.31: they reach `tool.execute.after` and are compressed with exit metadata intact. (#29, #33)
- **Credit caveman and ponytail.** Chisle's ruleset began as a merge of both MIT-licensed skills; their copyright notices are now in `LICENSE` and the README names them. (#37)

## [3.7.0] - 2026-10-04

Minor: a new agent. Also ships the contributor benchmark work merged since 3.6.1.

### Added
- **Antigravity support (agent twelve).** `npx chisle --only antigravity` writes the ruleset to `.agents/rules/chisle.md` in the current project with `trigger: always_on`, which Antigravity requires before it loads a workspace rule ([rules docs](https://antigravity.google/docs/rules)). Detected by the `antigravity` or `agy` (Antigravity CLI) command, or `~/.antigravity`. Project-scoped like Cursor and Kiro: run it once per repo, and `--update` refreshes it in place.
- **Replay breaks savings down by tool.** `benchmarks/replay-compress.js` prints outputs, chars before → after and chars saved per tool, for both Claude Code and Pi transcripts. (#30, [@anshlakhera048](https://github.com/anshlakhera048))
- **Agentic score reports turns.** `benchmarks/agentic/score.js` adds mean turns per run to the Overall table; the README tables now come from the script (5.42 vs 5.92 on the October cells). (#35, [@anshlakhera048](https://github.com/anshlakhera048))
- **A large-file agentic fixture.** `routing-catalog` plants a boundary bug in a 1,447-line courier module, to measure whether the context-diet rules pay off where files are big. Not yet run. (#36, [@Sinkleberg](https://github.com/Sinkleberg))
- **Charts for the October re-run and the Pi run**, generated from the raw cells and covered by `npm run check:chart`. (#34, [@anshlakhera048](https://github.com/anshlakhera048))

### Changed
- **The README is cut from 600 to ~260 lines.** It leads with the Pi chart, showing answer length and billed tokens side by side, since ponytail wins the bill. Every removed section moved verbatim to `docs/benchmarks.md` or `docs/usage.md`.
- **The site's Compare section shows the October transcripts**, not the June ones, with their real token counts. (#32, [@ZeroElemental](https://github.com/ZeroElemental))

### Fixed
- **`run-live.sh` retries failed cells.** A failed or killed call used to leave a partial `<task>__<arm>.json` that later runs skipped as cached; calls now write to a temp file and move it into place only on success. (#31, [@ZeroElemental](https://github.com/ZeroElemental))

## [3.6.1] - 2026-10-02

### Changed
- **OpenCode no longer compresses MCP tools unless you allowlist them.** It used to guess that a `server_tool` name was a read-only MCP tool. That name shows nothing about safety, so MCP tools now need `CHISLE_COMPRESS_TOOLS`. Tools that return source or change files (`read`, `edit`, `write`, `patch`, `apply_patch`, `multiedit`, notebook tools) are never compressed, even when that variable lists them. (#19, [@lextiz](https://github.com/lextiz))

### Fixed
- **OpenCode output now stays within `CHISLE_COMPRESS_MAX_CHARS`.** The final bound covers duplicate markers and short inputs, and an output that already carries a Chisle marker but is still over the limit is compressed again. Each elided output saves the full original to a spill file. Repeat-output detection is tracked per session, so concurrent sessions no longer overwrite each other's state. Saved characters are counted in the stats file. `--uninstall` removes the new `chisle-dedup` state. (#19)
- **Long error lines keep the part that matched.** A salvaged diagnostic line over the length cap is now windowed around the match instead of cut from the start. Every cut also avoids splitting a surrogate pair, so emoji and other non-BMP characters can't become broken text. This shared core runs for Claude Code, Pi and Copilot too; a 411-line ASCII build log replays byte-identical. ([receipt](benchmarks/results/2026-10-01-opencode-hardening.md))

## [3.6.0] - 2026-10-01

### Changed
- **The ruleset costs half as much per request: ~900 tokens, was ~1.8k.** It rides along on every request, so its size is paid again on each turn of an agent loop. `SKILL.md` was cut from 6,725 to ~3,300 injected chars, measured live at 1,779 → 877 tokens per request. Every rule and safety carve-out stays; the examples section, the destructive-op sample and the repetition went. ([results](benchmarks/results/2026-10-01-ruleset-trim.md))
  - **"Grep every caller before editing" is gone.** Both arms failed the one fixture that tests it 8 times in 12; it changed nothing and cost tokens every turn.
  - **The examples no longer mirror benchmark prompts.** The old ones answered `rest-graphql`, the auth expiry bug and `deadlock` almost verbatim, which taught the ruleset to its own test. The new ones (a timezone bug, a CDN) appear in no suite.
  - A 5-prompt live check caught the first cut doubling explanation length (28 → 60 lines); restoring "numbered steps" and "two tight paragraphs beat five headed sections" brought it to 39.
  - **Agent loops still cost a little more, not less.** Six fixtures × 6 seeds: pass rate ties (28/36 each), context +16%, cost +6.8%. Per-request logs split that: the ruleset adds ~0.9k tokens to every request (about 4% on these small repos), and the rest is turn count, which flipped direction between batches. ([agentic results](benchmarks/agentic/README.md))
  - The `What it sounds like` heading is gone, so it left the `sections.prose` group.
- **Every always-on ruleset now carries the structure rules.** The five generated rule files gain "numbered steps" and "two tight paragraphs beat five headed sections"; `AGENTS.md` and `GEMINI.md` (Codex, OpenCode, Hermes, Gemini) had no structure rule or terse-is-not-incomplete guard at all, and now have both.
- **The headline is re-measured: 83% of a bare model, not 52%.** A fresh 4-arm run (13 prompts × 2 seeds, current harness and rival versions) puts Chisle at 83% (95% CI 69–95%), the only arm below 100%; caveman 102%, ponytail 105%. It pays on long answers (77%) and breaks even on short ones (106%). The June 52% leaned on one outlier baseline (`cache`: 4,910 tokens, later runs 375–813) and on cells an old ruleset example may have primed. Site, README, `llms.txt`, metadata and share image now lead with the re-run; the June tables stay, marked superseded. ([results](benchmarks/results/2026-10-01-live-rerun.md))

### Fixed
- **The compressor never reached failing commands, and the docs implied it did.** Claude Code sends a failed call (a non-zero `Bash` exit included) to `PostToolUseFailure`, whose output schema allows only `additionalContext` (checked on 2.1.285), so no hook can shrink a failing test run. The site demo showed exactly that case, with a `34,120 → 612` figure head + tail could never produce; it now shows a successful 411-line build log with the real hook's numbers (37,745 → 8,756 chars, both mid-log warnings salvaged). The replay no longer counts failed results as savings; on today's corpus that moved 163 outputs to 162, so the per-output numbers stand.
- `run-live.sh` finds caveman's skill in its newer plugin-cache layout.
- The site's structured data no longer claims version 1.2.1.

### Added
- **Agentic benchmark instrumentation.** `ARMS` (with a `chisle-hook` arm wiring the shipped PostToolUse hook from `plugin.json`), `FIXTURES` and `RAW_DIR` select what runs where; each cell now records its tool calls and every request's prompt size. A new `noisylog` fixture prints 401 test results (17k chars) with one failure mid-log; since the run fails, no hook can compress it, so it measures whether the agent filters the log itself.
- **The long-answer suite has run.** `SUITE=large` (7 prompts) existed but had never been measured; it is half of the re-measured headline.
- **Tested and rejected: writing the ruleset in shorthand.** Telegraphic and near-unreadable variants cut characters 27% and 52% but tokens only 21% and 34%, broke the no-headings rule and grew visible answers 27%. ([results](benchmarks/results/2026-10-01-prompt-compression.md))

## [3.5.0] - 2026-09-19

### Added
- **Output styles are detected automatically.** Claude Code's output-style mechanism also governs prose structure, so an active style and Chisle's prose section issued directly contradicting instructions with no precedence between them: the style mandates tables and bullets for a comparison, Chisle's prose section forbids the ones the question didn't ask for. Chisle now reads the active style and steps its prose rules aside on its own — `/output-style Explanatory` and the prose section stops shipping, back to `default` and it returns. Nothing to configure. ([#17](https://github.com/JayPokale/Chisle/issues/17))
  - Detection reads the `outputStyle` key across Claude Code's own settings precedence: `.claude/settings.local.json` (where `/output-style` persists the selection), then `.claude/settings.json`, then the user settings file.
  - **Code rules never yield.** Output styles govern prose, not the efficiency ladder or the context diet, so only the prose section steps aside. The compressor is untouched.
  - **An explicit `sections.prose` always wins.** Only an unwritten key yields to detection, so a user who set `prose: true` keeps their prose rules alongside an active style. A non-boolean is not explicit and falls back.
  - Claude Code only. Pi has no output-style mechanism and is unchanged.
- **`sections.prose` / `sections.code` config.** Suppress Chisle's prose rules or code rules independently while keeping the other, via `~/.config/chisle/config.json`. Config-file only, no env override; absent, malformed or non-boolean falls back to enabled. Honoured at every runtime emission point — the SessionStart ruleset, its no-SKILL.md fallback, the per-turn reinforcement line, and pi-extension's SKILL.md load. Persistence, Thinking Is Billed Too, Auto-Clarity, When NOT to be lazy and Boundaries always ship, and the reinforcement line's Boundaries carve-out is emitted outside the code group so suppressing code rules cannot drop a safety rule. Thanks [@zaphod72](https://github.com/zaphod72) ([#15](https://github.com/JayPokale/Chisle/issues/15), [#16](https://github.com/JayPokale/Chisle/pull/16)).

### Fixed
- **The Pi extension did not load under OMP at all.** OMP (oh-my-pi) ships a subset of Pi's `sessionManager`, and chisle called `ctx.sessionManager.buildContextEntries()` unguarded inside `session_start`, so the extension threw `ctx.sessionManager.buildContextEntries is not a function` before it finished loading. `getBranch()` was reachable the same way. Both now read through a helper returning `[]` when the method is absent, the manager is missing, or the call throws; neither caller needs the data to be correct, only safe when unknown. A full Pi `sessionManager` takes exactly the path it did before. Thanks [@pyshivam](https://github.com/pyshivam) ([#14](https://github.com/JayPokale/Chisle/issues/14)).
- **Pi's fallback ruleset ignored `sections`.** `FALLBACK_RULES` carried no `##` headings, so the section filter could match nothing and a user's `sections.prose: false` was silently dropped the moment SKILL.md became unreadable. Restructured to match `chisle-activate.js`'s fallback, with the safety line outside both groups.

### Changed
- **The `sections` key is documented in the README, not in the prompts.** Documenting it in the five static rule files added 202 chars (~9%) to each always-on ruleset to describe a key those agents cannot read, and the `SKILL.md` paragraph spent tokens in every Claude Code and Pi session on configuration the model cannot act on. Both reverted; the five static files are byte-identical to 3.4.0 again.
- Guards for the one place SKILL.md content is duplicated into code: every prose/code heading constant must exist in SKILL.md, every SKILL.md heading must be classified (a new one would otherwise become silently always-on), and no `## ` line may hide inside a code fence, since the section filter splits on `/^## /m`.

## [3.4.0] - 2026-09-17

### Added
- **GitHub Copilot CLI tool-output compression.** The `postToolUse` hook now recognises Copilot CLI's flat camelCase payload (`toolName` + `toolResult.textResultForLlm`) and replies with `modifiedResult`, reusing the same scrub -> dedup -> elide core as every other agent. Copilot state (dedup/spill/stats) lives under `~/.copilot` via a new `getCopilotDir()`, never `~/.claude`. Copilot's `view`/`create`/`edit` are excluded for the same reason `Read`/`Edit`/`Write` are. Detection is structural, so the Claude/Pi path is untouched. Thanks [@ishaksar](https://github.com/ishaksar) ([#11](https://github.com/JayPokale/Chisle/pull/11)).
  - Installer wiring for Copilot hooks is deliberately not included yet; the compression core is in place but Copilot is not yet advertised as having the input axis.
- **OpenCode tool-output compression.** `npx chisle --only opencode` now also installs a native OpenCode plugin (`~/.config/opencode/plugins/chisle.js` + the zero-dep compressor core in `chisle-hooks/`). It elides oversized read-only tool output (bash, grep, glob, webfetch, MCP `server_tool` results) via two hooks, reusing the exact scrub+elide core the Claude/Pi hook uses; `read`/`edit`/`write` stay untouched (even under `CHISLE_COMPRESS_TOOLS`).
  - `tool.execute.after` rewrites `output.output` in place. For outputs under OpenCode's on-disk store limits (~50 KB / 2000 lines) the mutation persists onto the tool part's `state.output`, so every later turn reuses the compressed form.
  - `experimental.chat.messages.transform` re-applies compression over completed tool parts just before parts become model messages — a request-time safety net for full output the store still holds (e.g. recorded before install). Idempotent: parts already carrying the `[chisle:` marker are skipped.
  - Measured on gpt-5.5: a 30 KB / 999-line `cat` (kept full by OpenCode) shrank to ~3.3 KB, cutting the tool-ingestion step from 13,382 to 1,747 fresh input tokens (-87%) with a byte-identical, correct answer.
  - Spill/recovery files live under `~/.config/opencode/`. Kill switch `CHISLE_COMPRESS=0`, disable by default with `CHISLE_DEFAULT_MODE=off`. Uninstall removes the plugin, its core, and spill/state. This closes the one axis static-rule hosts previously could not get (see `docs/agent-portability.md` feature map).
- **OpenCode support.** `npx chisle --only opencode` appends the fenced Chisle ruleset to the global `~/.config/opencode/AGENTS.md` (existing instructions preserved, refresh only under `--force`/`--update`) and copies the bundled skills into `~/.config/opencode/skills/` for on-demand loading via the native `skill` tool. No `instructions` entry, no second system message. Uninstall removes only the fenced block and the `chisle*` skill dirs.
- **Hermes Agent support.** `npx chisle --only hermes` copies the bundled skills verbatim into `~/.hermes/skills/` (Agent Skills standard, `/chisle` commands). No ruleset injection, no config rewrite. Portable via `CHISLE_HOME`; uninstall prunes only owned skill dirs.
- Shared `writeFencedRuleset` helper: Codex and OpenCode now share one append/refresh path (behavior unchanged, covered by a refactor-guard test).

### Fixed
- **`CHISLE_COMPRESS_TOOLS` could defeat the `Read`/`Edit`/`Write` exclusion.** The override replaces the allowlist, and on the Claude and Copilot paths it was consulted *before* any exclusion check — so `CHISLE_COMPRESS_TOOLS=Read` genuinely re-enabled compression of `Read` output. That output feeds `Edit`'s `old_string` matching, so eliding it can make the model edit text it never saw. The Pi extension (`NEVER_COMPRESS`) and the OpenCode path (`UNSAFE_TOOLS_OPENCODE`) always checked first; all four paths now do. The exclusion is a correctness guarantee, not a default.
- **A failed install reported success.** `spawnSync` returns `{ status: null, error: ENOENT }` when the target CLI is not on `PATH` (and `{ status: null, signal }` on a signal death), and the `(r.status || 0) === 0` check read that `null` as `0`. On a machine without `gemini` or `pi`, `npx chisle` printed `installed: gemini` and exited `0` while installing nothing. Four call sites shared the pattern; all now require an explicit zero exit. `--dry-run` still reports success.
- **The OpenCode compressor core could fail to load.** OpenCode's config dir declares `"type": "module"`, which Node applies to every `.js` beneath it — including the CommonJS core copied to `plugins/chisle-hooks/`. It then threw `ReferenceError` on its first `require`, taking the plugin with it. The installer now writes `chisle-hooks/package.json` pinning `"type": "commonjs"`. Bun tolerated this; Node did not.
- **A compressed Copilot tool result was always labelled `success`.** The reply builder hard-coded `resultType: 'success'`, so compressing the output of a call that errored relabelled it. It now echoes back the `resultType` it was given.

### Changed
- **Benchmarks publish their results.** `benchmarks/README.md`, `quality/README.md` and `agentic/README.md` described how to run each suite but printed no numbers. All three now carry result tables regenerated from the committed raw data by the deterministic graders — including both null results (Fisher p = 1.000 on correctness and on the agentic suite) and the agentic cost regression ($0.0276 vs $0.0269).
- `benchmarks/quality/README.md` claimed 20 maths and 12 coding items; the real counts are 32 and 20. The table predated the `hard` tier and only ever counted `base`.
- `SECURITY.md` declared Chisle "pre-1.0" and listed `0.x` as the supported line, several majors out of date.
- Support routing: `SUPPORT.md` is now a routing table and `.github/ISSUE_TEMPLATE/config.yml` points questions at GitHub Discussions Q&A rather than the issue tracker.
- CI runs `scripts/build-samples.js --check` alongside the rule and chart checks, in both the test and publish workflows.

## [3.3.0] - 2026-09-13

### Added
- **Elision is recoverable.** The compressor used to delete the middle of an oversized
  output outright. If the agent then needed a line from it, the only way back was
  re-running the command: more expensive than the elision saved, and simply wrong when
  the command is not idempotent (a test run, a build, a `git log` at a moment in time).
  The full output now spills to `<config>/chisle-spill/` first and the marker carries the
  path, so recovery is a targeted grep. Newest 40 kept, mode 0600, `CHISLE_COMPRESS_SPILL=0`
  to disable, removed by `--uninstall`. Best-effort: a failed spill still elides, just
  without the escape hatch.
  Credit where due: this is the failure mode the
  [THOL benchmark](https://github.com/pi-infected/token-harness-optimizer-leaderboard)
  names as reason #2 that compressors fail to pay for themselves. No code was taken from
  any other project.

## [3.2.1] - 2026-09-13

### Added
- **`npx chisle --update`.** Refreshes every agent that already has Chisle and installs it
  into none that don't.

### Fixed
- **The documented upgrade command did nothing.** The README said re-running the installer
  "is idempotent and overwrites the previous copy". It is not: every install path (Claude
  plugin, Claude standalone hooks, Pi, Gemini, Codex, and all five project-rule agents)
  skips when Chisle is already present, so an upgrade run printed a success summary and
  changed no files. `--update` pairs the existing force paths with an installed-or-not
  check, and the README and website now document it, including the `npx chisle@latest` pin
  that stops npx serving a cached copy of the package.

## [3.2.0] - 2026-09-13

### Added
- **Deliberation budget rule ("Thinking is billed too").** The Pi benchmark exposed a
  gap the ruleset never addressed: every rule trimmed what the model *writes*, nothing
  trimmed what it spends getting there. On the six-task Pi run Chisle produced the
  smallest visible answers of any arm (814 tokens vs ponytail's 1,027) and still billed
  more (1,328 vs 1,265), because 39% of its output was reasoning against ponytail's 19%.
  The new rule makes the ladder an explicit stopping rule rather than a checklist to walk
  aloud, and it keeps the existing carve-out intact: never think less about understanding
  the problem. Added to `skills/chisle/SKILL.md`, the `build-rules.js` body, and
  `AGENTS.md`/`GEMINI.md`.
  **Unvalidated:** the mechanism is measured, the fix is not. Re-running the Pi arm is
  the only thing that settles whether it works.

- **`npx chisle --stats`.** The compressor has always kept a savings ledger at
  `<config>/.chisle-compress-stats.json`, but nothing could read it except the statusline
  badge, so the answer to "how much did this save me" was a repo clone away
  ([#8](https://github.com/JayPokale/Chisle/issues/8), asked by
  [@cosjef](https://github.com/cosjef)). The flag prints saved chars, estimated tokens, and
  the compressed-output count. Read-only, creates nothing, refuses a symlinked ledger, and
  treats a corrupt one as empty rather than trusting it.
  It reports the **input axis only**. Elided chars have a real baseline; the output axis has
  none, and is measured with benchmark arms instead. Blending them would invent the number.

### Changed
- **Em dashes removed from the README, docs, website, and rulesets.** Prose only; raw
  benchmark transcripts, `samples.json`, and the compressor's own elision marker are left
  byte-exact, since editing those would falsify committed receipts.
- **Website updated for the Pi release.** Agent count, install commands, the Pi package
  path, the corrected input-axis claim, and a new benchmark section publishing the Pi arm,
  including the billed-output row Chisle lost to ponytail.
- **Contributor avatars removed from the site.** The "Built in the open" section keeps its
  copy and links; `getContributors()` had no other caller and went with them.

## [3.1.0] - 2026-09-11

### Added
- **Pi harness integration.** New zero-dependency Pi package extension supplies the always-on ruleset, `/chisle` and natural-language toggles, footer savings badge, and `tool_result` compression while preserving `details`, `isError`, and `usage`. Parallel sibling results cannot dedup one another; `read`, `edit`, and `write` are always untouched.
- **Pi install and replay support.** `npx chisle` detects Pi and delegates package settings to `pi install` / `pi remove`; `--only pi`, `--dry-run`, and scoped uninstall are covered. `package.json` exposes the extension and Agent Skills resources. Transcript replay reads Pi session JSONL and reports marginal savings after Pi's native 50KB/2,000-line truncation.
- **Pi receipts.** Committed 24 raw live event streams plus normalized cells. Chisle used 61% of vanilla billed output versus ponytail's 59%, while producing the smallest visible answers (37%) and fewest lines (37%). Local Pi replay measured 27.4% marginal tool-output reduction after native truncation. ([#6](https://github.com/JayPokale/Chisle/issues/6))

### Fixed
- **`CHISLE_DEFAULT_MODE=off` blocked explicit activation.** It now controls session startup only; `/chisle` or an activation phrase enables the current Claude Code or Pi session as documented.
- **Duplicate hook registration made dedup destroy first-seen tool output.**
  When `chisle-compress-output.js` was registered twice (plugin manifest plus a
  leftover standalone entry in `settings.json`), both copies ran on the same
  tool call and shared one state file: copy A stored the output hash, copy B
  matched it and replaced content the model had never seen with a
  `[chisle: output byte-identical to the previous <tool> result …]` marker.
  `dedupCheck` now records the payload's `tool_use_id` alongside the hash and
  skips the marker when the match comes from the same tool call. Old
  string-valued state entries still load, and a payload without a
  `tool_use_id` keeps the previous behaviour. A genuine re-run is a different
  tool call, so real dedup still fires.
  ([#4](https://github.com/JayPokale/Chisle/issues/4), reported by
  [@aermak](https://github.com/aermak))
- **The installer left both registrations live.** `installClaude()` picked one
  wiring path per run and never removed the other's, so a machine that once
  fell back to standalone hooks kept them after the plugin installed. The
  plugin branch now strips `chisle-` entries from `settings.json`.

## [3.0.0] - 2026-07-28

### Changed
- **BREAKING: one mode. `lite`, `full` and `ultra` are gone.** Three dials on a
  tool whose argument is "fewer knobs" was the joke writing itself, and only the
  middle setting was ever benchmarked. `/chisle` turns it on, `/chisle off`
  turns it off. A stray `/chisle full` still just activates, so old habits keep
  working.
  - Compressor thresholds are now fixed at the old `full` values
    (8k chars, 60 head lines, 40 tail) — the published numbers were measured
    there. `CHISLE_COMPRESS_*` still overrides them.
  - `CHISLE_DEFAULT_MODE` and `config.json` `defaultMode` now take `on` / `off`.
    An existing `lite`/`full`/`ultra` value is no longer valid and falls through
    to the default, which is `on` — so the tool stays enabled either way, and
    SessionStart says once that the setting no longer does anything.
  - Statusline renders `[CHISLE]` only; the `[CHISLE:ULTRA]` variant is gone.
  - Note for anyone re-deriving the benchmarks: the injected ruleset changed
    with this release (the intensity table left SKILL.md), so a fresh run will
    not reproduce the committed cells byte-for-byte.

### Fixed
- **Tool-output compression never actually applied.** The `PostToolUse` hook
  returned the compressed text as a bare string, but Claude Code validates
  `updatedToolOutput` against the tool's own output schema — and object-shaped
  results (`Bash` → `{stdout, stderr, …}`) rejected it every time with
  `expected object, received string`. The hook ran, reported savings, and the
  model still received the full output. `rebuildResponse()` now puts the
  compressed text back into the original shape and skips shapes it cannot
  rebuild rather than emitting a replacement the harness will refuse.
  Found and diagnosed with transcript evidence, plus the fix, by
  [@sovdchains](https://github.com/sovdchains) (#3).
- **The stats file counted savings that never happened.** `recordSavings()`
  ran before the replacement was emitted, so `.chisle-compress-stats.json` and
  the statusline `⇣` badge credited every compression the harness went on to
  reject. It now records only when a replacement is actually sent. Same report
  (#3).
- **The full ruleset was re-injected on every resume, clear and compact.**
  `SessionStart` matches `startup|resume|clear|compact`, and the hook never
  read `source`, so all four re-sent the whole ~1.6k-token ruleset. Only
  `startup` now sends it; the rest get a 27-token reactivation line, since the
  per-turn `UserPromptSubmit` reminder already restates the active behaviour.
  Measured across 173 real sessions — including the observation that the
  overhead was cancelling most of the compressor's savings, and that the
  standing instruction load was competing with the user's actual requests — by
  [@enc0ded](https://github.com/enc0ded) (#2).

## [2.0.0] - 2026-07-28

### Changed
- **Renamed project: RDXmin → Chisle.** Package, plugin, skills
  (`chisle`, `chisle-audit`, `chisle-review`, `chisle-help`), commands
  (`/chisle`, `/chisle-audit`, `/chisle-review`, `/chisle-help`), env vars
  (`CHISLE_*`), config path (`~/.config/chisle/`), and all per-agent rule
  mirrors renamed to match. Entries below predate the rename and refer to
  the project by its former name, RDXmin.

Published to npm as `chisle`; `rdxmin` deprecated with a pointer.

## [1.2.2] - 2026-07-11

### Added
- Website: [rdx.jaypokale.me](https://rdx.jaypokale.me) — npm/README homepage
  now points there. Site lives in `site/`, ships in neither the npm package
  nor the plugin install.

## [1.2.1] - 2026-07-11

### Fixed
- **Windows statusline never rendered** — `rdx-statusline.ps1` combined
  `Get-Content -Raw -TotalCount`, which are mutually exclusive in every
  PowerShell; the throw was swallowed by `SilentlyContinue`, the empty mode
  hit the whitelist default, and the badge silently exited. Cap the string
  after a plain `-Raw` read instead. Reported by
  [@TDimovski](https://github.com/TDimovski) (#1).
- `rdx-statusline.ps1` now refuses symlinked/reparse-point flag and stats
  files, matching the `.sh` guard.

## [1.2.0] - 2026-07-09

### Added
- Major-version update notice on session start (registry check cached 3 days,
  `RDX_UPDATE_CHECK=0` kill switch).
- Contributor credits: `package.json` contributors, README contributors
  section with auto-updating contrib.rocks image.

### Changed
- CI: actions bumped to v5; publish step idempotent (skips versions already
  on npm).

## [1.1.0] - 2026-07-07

Same content as 0.2.0 plus the total-bill chart redesign. The version jumps
past 1.0.0 because the repo's very first commit shipped `"version": "1.0.0"`
before being re-numbered to 0.1.0 — plugin resolvers with that payload cached
treat every 0.x release as a downgrade and silently keep serving the ancient
code. 1.0.0 is skipped forever; nothing may ever claim it again.

## [0.2.0] - 2026-07-07

### Added
- **Tool-output compression (input axis)** — `PostToolUse` hook
  (`hooks/rdx-compress-output.js`) elides the middle of oversized tool results
  before the model reads them: head + tail kept, up to 12 error-like lines
  salvaged from the cut. Deterministic, zero LLM, zero network, zero deps.
  Allowlist-only for correctness (Bash/Agent/WebFetch/WebSearch/Grep/Glob/
  `mcp__*` — never Read/Edit/Write, whose exact bytes feed later edits).
  Thresholds track the `/rdx` level (lite 16k / full 8k / ultra 5k chars);
  env-tunable; `RDX_COMPRESS=0` kill switch. Wired via plugin manifest and the
  standalone installer (settings merge grew `matcher` support).
- **Measured, not estimated:** across 171 real transcripts, tool output is
  67.5% of context content; the shipped compressor replayed over that corpus
  shrinks eligible outputs ~46% (receipts + reproducible replay script:
  `benchmarks/replay-compress.js`, `benchmarks/results/2026-07-07-input-axis.md`).
- Savings ledger (`.rdx-compress-stats.json`, measured chars elided) rendered
  by both statuslines as `⇣9k tok` — this one has a real baseline, unlike the
  fabricated output-side counter removed in 0.1.0.
- **Context Diet** ruleset section (all 8 agents): fetch the slice, not the
  file — Grep before Read, offset/limit reads, filter long output at the
  source. Prevention for the `Read` whale the compressor must not touch.
- 15 new tests (compressor correctness guardrails, allowlist, kill switch,
  never-throws). Suite: 49.

### Added (2026-07-07, second pass)
- **Scrub tier** (lossless) in the output compressor: ANSI/OSC escape strip,
  blank-run collapse, `line repeated N×` collapse — applies to medium outputs
  below the elision threshold. Techniques adapted from headroom's transform
  set, implemented zero-dep. Replay: 53 outputs touched in full mode (was 39),
  ~61k tokens one-shot on the measured corpus.
- **Dedup tier**: a tool output byte-identical to that tool's previous output
  in the *same session* becomes a one-line marker (the copy is already in
  context). Session-scoped by hook `session_id` — never fires across sessions,
  where the earlier copy wouldn't be in context; skipped when no session id.
  0 hits in the replay corpus — labeled speculative, `RDX_COMPRESS_DEDUP=0`.
- README rebuilt around the three-axis story with verified numbers and a
  prior-art table (real repo links); CONTRIBUTING corrected (wrong test glob
  that matched zero files, missing compressor row, stale savings-counter
  mention, checklist aligned with the deliberate build-rules mirror).

### Verified / Fixed (2026-07-07 re-verification)
- June benchmark numbers reproduced exactly from committed raw cells (billed
  `usage.output_tokens`); metric now stated explicitly — on the alternative
  visible-answer metric the June data held one RDXmin over-baseline cell.
- **Retired the "0 backfires" claim.** A fresh 24-cell run against the
  *installed* caveman/ponytail plugins produced one RDXmin backfire
  (rest-graphql, 173% billed) vs caveman 5/6 (worst 424%) and ponytail 4/6.
  Combined 20-task ledger: RDXmin 1, caveman 6, ponytail 8. All 24 fresh
  answers graded correct — no accuracy loss in any arm.
- Root-caused the backfire (comparison prompts → headed pro/con bullet walls,
  structure the ruleset already banned but too weakly) and hardened the rule;
  re-validated live at 93% of a fair 3-trial vanilla baseline (was 145%).
  Writeup: `benchmarks/results/2026-07-07-verify-rerun.md`.
- Fixed two-sources-of-truth bug: `scripts/build-rules.js` carried its own
  rule BODY, so SKILL.md edits never reached the per-agent copies (CI checked
  the copies against the same stale BODY — green while wrong). BODY updated +
  labeled as a manual mirror.
- Benchmark harness: competitor skills resolve from installed plugin cache,
  arms run in parallel per task, fresh-run dir override (`run-live.sh [model]
  [raw-dir]`, `RAW_DIR=` for `aggregate.js`).

## [0.1.0] - 2026-06-29

### Added
- Unified efficiency mode: zero-fluff prose + YAGNI-first code, always active together.
- **`/rdx-audit`** — one-shot audit of a diff/file/repo across both axes: over-engineered
  code *and* bloated prose/docs/comments, ranked biggest-cut-first. Neither a code-only
  auditor nor a prose compressor does both; this is the union.
- **Reliability finding** (14 tasks, 2 models): RDXmin never exceeded the no-tool token
  baseline (worst case 83%), while caveman hit 130% once and ponytail 227% on 4 tasks. The
  honest value prop is "no failure mode," not "tersest on every task." See
  `benchmarks/results/2026-06-29-reliability.md`.
- `/rdx` command with `lite` / `full` / `ultra` levels; natural-language activation.
- SessionStart + UserPromptSubmit hooks with symlink-safe flag handling (`O_NOFOLLOW`, 0600).
- Statusline badge `[RDX]` / `[RDX:ULTRA]` (bash + PowerShell). Shows plan rate-limit
  usage + reset countdown, or session cost (`$`) on API keys — read from Claude's
  statusline JSON, no extra API calls. No fabricated "tokens saved" counter (an earlier
  build's `turns × 350` estimate was removed; a live session has no baseline to measure against).
- **`npx rdxmin` installer** — auto-detects 8 agents (Claude Code, Gemini, Codex,
  Cursor, Windsurf, Cline, Kiro, Copilot) and installs for each. Flags: `--list`,
  `--only`, `--dry-run`, `--force`, `--uninstall`, `--config-dir`, `--help`. Claude path
  does a plugin install with automatic fallback to standalone hooks + JSONC-safe
  `settings.json` merge. Idempotent; clean round-trip uninstall.
- `curl | bash` and `irm | iex` shims delegating to the Node installer.
- Multi-agent distribution: Cursor, Windsurf, Cline, Kiro, Codex, Gemini, Copilot rule copies, generated from one source via `scripts/build-rules.js`.
- **Live 4-arm benchmark** (`benchmarks/run-live.sh` + `aggregate.js`): vanilla vs
  caveman vs ponytail vs rdxmin over 24 real model runs, isolated so the arm is the
  only variable. Raw outputs committed under `benchmarks/results/raw/`. README chart and
  numbers are generated from this real data (replacing an earlier chart modeled from
  hand-authored examples). Finding: rdxmin is leanest on coding tasks; on pure prose a
  dedicated prose compressor wins — stated plainly, not cherry-picked.
- Chart generator (`scripts/build-chart.js`, reliability worst-case from real cells) + promptfoo config.
- npm trusted publishing (OIDC, provenance) + GitHub Release workflow on `v*` tags.
- Test suite: 34 tests across flag safety, tracker, settings merge, installer integration. CI on Node 18/20/22.

### Fixed
- Deactivation no longer triggers on unrelated sentences that merely mention "rdx"
  alongside "off"/"stop" (e.g. "use rdx to turn off the logger"). Now requires the
  off-verb to target rdx directly. Regression-tested.

### Notes
- Statusline reads live rate-limit/cost from Claude's JSON; no per-session "savings" figure is invented.
- Example outputs are representative/illustrative; the *measurement* over them is reproducible.
