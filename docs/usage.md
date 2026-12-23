# Usage, config and FAQ

The details the [README](../README.md) leaves out.

## Upgrading

```bash
npx --allow-git=root github:yungSNAT/Puritanical --update
```

That refreshes every agent that already has Puritanical and installs it into none that don't. Plain `npx --allow-git=root github:yungSNAT/Puritanical` does not upgrade: every install path skips what is already present, so an upgrade run reports success and changes nothing. `--update` pairs the refresh with that check.

Puritanical was formerly Chisle. From a Chisle install, `--update` moves the old state and settings to the new names and replaces the old plugin, extension, hooks, skills and rule blocks; [INSTALL.md](../INSTALL.md#upgrading-from-3x) lists what it covers.

Update one agent at a time with `--only`:

```bash
npx --allow-git=root github:yungSNAT/Puritanical --update --only claude     # or: claude plugin update puritanical@puritanical
npx --allow-git=root github:yungSNAT/Puritanical --update --only pi         # or: pi install git:github.com/yungSNAT/Puritanical
npx --allow-git=root github:yungSNAT/Puritanical --update --only gemini     # or: gemini extensions install https://github.com/yungSNAT/Puritanical
npx --allow-git=root github:yungSNAT/Puritanical --update --only codex
npx --allow-git=root github:yungSNAT/Puritanical --update --only opencode   # ruleset + skills + the compression plugin
npx --allow-git=root github:yungSNAT/Puritanical --update --only hermes
```

Cursor, Windsurf, Cline, Kiro, Copilot and Antigravity keep their rule file **inside the repo**, because that is how those agents load rules:

```bash
cd ~/code/my-project
npx --allow-git=root github:yungSNAT/Puritanical --update --only cursor
```

`--update` looks for that file in the current directory, so running it from `~` reports "Nothing to update" even when the project is set up correctly. Run it once per repo that has one. Full table, including what each agent's update actually refreshes: [INSTALL.md](../INSTALL.md#per-agent).

Not sure what you are running? `npx --allow-git=root github:yungSNAT/Puritanical --list` prints the agents it detects, and `claude plugin list` shows the installed plugin and its version.

Puritanical checks this fork's GitHub releases on session start and mentions it once when a **major** version is out
 (cached 3 days, `PURITANICAL_UPDATE_CHECK=0` to silence). Minor and patch releases stay quiet on purpose.

Upgrading to 3.0.0 from 2.x needs nothing: a `lite`/`full`/`ultra` value in `PURITANICAL_DEFAULT_MODE` or `config.json` is no longer meaningful, falls through to the default, and Puritanical stays active. It says so once so the setting is not ignored silently. Replace it with `on`/`off` or delete it.

## Claude Code plugin (marketplace)

```bash
claude plugin marketplace add yungSNAT/Puritanical   # register the marketplace
claude plugin install puritanical@puritanical              # enable the plugin
```

## Pi package

```bash
pi install git:github.com/yungSNAT/Puritanical
```

The package loads the zero-dependency extension and `puritanical` skill globally. Pi extensions run with your user permissions; review the source before installation. Project-local installs (`pi install -l git:github.com/yungSNAT/Puritanical`) load only after you trust that project.

## Where the savings show up

Two places, both measured rather than estimated:

```bash
npx --allow-git=root github:yungSNAT/Puritanical --stats      # what the compressor has saved, cumulative
```

```text
puritanical: tool-output savings

  saved:      88,967 chars  (~22,241 tokens)
  outputs:    18 compressed, 4,943 chars each on average
```

Every trim counted there happens before the text is first sent to the model: the hook, command wrapper or MCP proxy replaces a tool result on its way in. A provider's prompt cache holds a prefix only while it stays byte-identical, so a trim of text already sent would force the rest of the conversation to be written to the cache again. A trim made before the first send cannot, which `tests/test_cache_prefix.js` checks for every writer of the ledger. One path is outside the count: OpenCode's request-time pass can compress a tool part already sent uncompressed (for example, one recorded before installation), which can cost one cache rewrite from that part onward, and it records nothing in the ledger.

In Claude Code the statusline badge carries the same number live: `[PURITANICAL] ⇣22k tok`. Pi shows it in the footer for the current session.

This is the **input axis only**, and deliberately so. Chars elided have a real baseline, since the hook knows exactly what it cut. The output axis has none: there is no way to know what the model would have written without the ruleset, so no counter can measure it. Benchmark arms measured it for Chisle's earlier prose rules; the current prose rules have not been measured. A number that blended the two would be inventing the interesting half.

### Before-and-after report

`puritanical-tools report` (the Rust tool in `tools/`) writes a Markdown report, and with `--svg <file>` a card, from figures it measures itself:

```bash
puritanical-tools report build.log test.log \
  --audit-before audit-before.txt --audit-after audit-after.txt \
  --stats ~/.claude/.puritanical-compress-stats.json --svg report.svg > report.md
```

- Each saved tool output: its UTF-8 bytes before and after the compressor's generic tiers, run through the same core with the hook's default limits (no command filter). A file that is not UTF-8 text is refused.
- Each saved `puritanical-audit` output: its finding lines, counted by kind.
- The savings ledger: characters removed and outputs compressed, as the hook recorded them.

Sizes are bytes or characters, never estimated tokens. Every input is optional, but give at least one. Tool output paths appear in the report as you give them, so pass relative paths if you will share it; the ledger appears by file name alone. Each file is read whole into memory.

### MCP server

`puritanical-tools mcp` serves the report and the audit over stdio MCP, so a host without Puritanical's skills or hooks can use them. It speaks both the stateless 2026-07-28 revision and the 2025-06-18 and 2025-11-25 revisions, which start with `initialize`. Its tools are read-only:

- `report`: the before-and-after report above, as Markdown (no SVG file is written).
- `compress`: one file's text after the compressor's generic tiers, with its bytes before and after; the text alone when that would not be smaller.
- `audit_findings`: the finding lines in a saved `puritanical-audit` output, counted by kind.
- `audit_instructions`: the `puritanical-audit` instructions, for running the audit in that host.

```json
{ "mcpServers": { "puritanical": { "command": "puritanical-tools", "args": ["mcp"] } } }
```

Paths are relative to the directory the server starts in: an absolute path or one containing `..` is refused before any lookup, and a path through a symbolic link or junction is refused before the link is followed, wherever it points. The file opened is then checked again, so another local process that swaps in a link between the check and the read gets a refusal: on Linux, macOS and Windows always, as the check takes the open file's own path from the system (the check is by path, so a folder mounted into the working root counts as inside it, and a file hard-linked into the root is inside when opened by its name there, whichever other names it has); on other Unix systems (the BSDs) unless it swaps the link out and back in during that check. A file that is not UTF-8 text is refused. A message over 1 MiB and a file over 16 MiB are refused. No tool writes a file or starts a process.

## Trim unused tool schemas and skill descriptions (Claude Code)

Every request carries the schema of every loaded tool and a description of every skill, whether or not the model ever uses them. `npx --allow-git=root github:yungSNAT/Puritanical tools` reads your own transcripts and shows each heavy tool's schema size next to how often you called it in the last 30 days:

```bash
npx --allow-git=root github:yungSNAT/Puritanical tools                        # report only, changes nothing
npx --allow-git=root github:yungSNAT/Puritanical tools trim                   # deny the heavy tools you have not used
npx --allow-git=root github:yungSNAT/Puritanical tools trim --also Artifact   # also deny a rarely used one you pick
npx --allow-git=root github:yungSNAT/Puritanical tools restore                # remove exactly what trim added
```

`trim` writes whole-tool entries to `permissions.deny` in `settings.json`, which drops those schemas from every request, and lists skills the model never invoked as `skillOverrides: { name: "name-only" }`, which keeps them listed and callable by name without their descriptions; it never denies core tools (Bash, Read, Edit, Write, Grep, Agent and the like) or MCP tools, and leaves your own deny rules and skill overrides alone. `--days N` changes the window, `--dry-run` previews. `npx --allow-git=root github:yungSNAT/Puritanical --uninstall` also removes what `trim` added. On the agentic suite it cut cost per request by 10% with no trimmed tool ever needed.

## Resume nudge (Claude Code)

The prompt cache lives about an hour. When you send the first prompt after a gap of more than 60 minutes and the session holds 150k+ tokens of context, Puritanical shows one line suggesting `/compact` (keep a summary) or `/clear` (new task), because that turn re-sends the whole context and every later turn re-reads it. It never blocks the prompt and the model never sees it.

## See what it would do, before it does it

```bash
npx --allow-git=root github:yungSNAT/Puritanical --dry-run    # prints every file it would touch, changes nothing
```

Want the savings measured on your own work rather than ours? Clone the repo and replay the compressor over local transcripts. It reads them locally, writes nothing, and reports the input the hook would have stripped:

```bash
git clone https://github.com/yungSNAT/Puritanical && cd Puritanical
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- replay       # Claude Code
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- replay pi    # Pi; marginal over Pi's native truncation
```

## Usage

| Command | Effect |
|---------|--------|
| *(nothing)* | On automatically every session after install |
| `/puritanical` | Re-activate if you'd stopped it |
| `/puritanical off` | Deactivate |
| `stop puritanical` | Deactivate (ruleset *and* input-side compression) |
| `normal mode` | Deactivate |

Natural language works too: "activate puritanical", "puritanical mode", "puritanify this". Code symbols, function/API names, and error strings stay verbatim, so only the noise around them compresses.

## Config

**On by default.** After install, Puritanical activates automatically every session, with no `/puritanical` needed. Set `off` to stay dormant until you type `/puritanical`:

```bash
# env var (highest priority)
export PURITANICAL_DEFAULT_MODE=off

# config file (persists across shells)
~/.config/puritanical/config.json → { "defaultMode": "off" }
```

On Windows the default file is `%APPDATA%\puritanical\config.json`.
If you set `XDG_CONFIG_HOME`, use its `puritanical` subdirectory instead.

Resolution: env var → config file → `on`. Valid: `off`, `on`.

**Output styles are detected automatically.** Claude Code's output-style mechanism also governs
prose structure and tone, so an active style and Puritanical's prose section give conflicting
instructions: the style can mandate tables and bullets for comparisons, whilst Puritanical's prose section
asks for plain, answer-first sentences and structure only where the content needs it. Puritanical now reads the active style and
steps its prose rules aside on its own. Nothing to configure: run `/output-style Explanatory` and the
prose section stops shipping; switch back to `default` and it returns.

The code rules, the ladder, the context diet and the compressor are all unaffected — output styles
govern prose, so only the prose section yields.

Detection reads the `outputStyle` key across Claude Code's own settings precedence
(`.claude/settings.local.json`, where `/output-style` writes, then `.claude/settings.json`, then
`~/.claude/settings.json`). Claude Code only — Pi and OpenCode have no output-style mechanism, so
there is nothing to detect and nothing changes for them.

**Suppress a rule group manually.** The same `sections` key gives explicit control, and it always
beats detection — set `prose: true` to keep Puritanical's prose rules even with a style active:

```json
{ "sections": { "prose": false } }
```

`sections.prose: false` suppresses the prose rules; `sections.code: false` suppresses the code
rules. Config file only, no env override. Anything absent, malformed, or non-boolean falls back to
enabled, which is also what lets automatic detection apply — only an explicitly written boolean
overrides it. With no style active and nothing configured, the emitted ruleset is byte-identical to
before either feature existed. The always-on sections
(Persistence, Thinking Is Billed Too, Auto-Clarity, When NOT to be lazy, Boundaries) ship regardless
of either setting.

Scope: this only affects the runtime-hook agents that read `skills/puritanical/SKILL.md` live — Claude
Code and Pi. The eight static-rule agents built by `tools/src/rules.rs` (Cursor, Windsurf,
Cline, Kiro, Antigravity, Codex, Gemini, Copilot) get flat files baked at build time with no runtime config to
read, so they can't honor this key.

## Multi-agent

Ships to thirteen agents: Claude Code and Pi get both axes, live `/puritanical` toggling, and a status badge; OpenCode gets both axes too (the global fenced ruleset, on-demand skills and a native compression plugin) but no live toggle; Copilot CLI gets both axes through its global instructions file and a `postToolUse` hook, also without a live toggle; Cursor, Windsurf, Cline, Kiro, Antigravity, Codex, Gemini, and Copilot get the always-on ruleset, and Antigravity CLI sessions can also get the command wrapper through a `PreToolUse` hook, opt-in with `PURITANICAL_ANTIGRAVITY_WRAP=1` (see [the limits](../INSTALL.md#config); not on Windows); Hermes gets the skills as `/puritanical` commands. `npx --allow-git=root github:yungSNAT/Puritanical mcp wrap` adds MCP tool-output compression to Cursor, Windsurf, Cline, Kiro, Gemini, Qwen Code, Copilot CLI, Antigravity, Codex and GitHub Copilot in VS Code ([details](../INSTALL.md#mcp-output-compression-any-agent)). Per-agent static copies come from `tools/src/rules.rs`; Pi uses its package extension plus the Agent Skills standard. See [agent portability](agent-portability.md).

## Prior art & what stacks with it

Puritanical borrows the best published token-saving techniques and implements the ones that fit a zero-dep hook; the rest stack cleanly alongside it:

| technique | source | in Puritanical? |
|---|---|---|
| YAGNI/lazy-code ruleset | [ponytail](https://github.com/dietrichgebert/ponytail) | ✅ Puritanical's code rules started from it |
| Tool-output elision (head/tail) | [headroom](https://github.com/headroomlabs-ai/headroom)-style, proxy-free | ✅ hook, no proxy, works on subscription OAuth |
| ANSI strip / log crush / dedup | headroom transforms | ✅ scrub + dedup tiers |
| Command-aware output filters | [RTK](https://github.com/rtk-ai/rtk)-style ([writeup](https://andrewpatterson.dev/posts/token-savings-rtk-headroom/)) | ✅ follows RTK's design (command rewriting, output shapes) in the same hook, no binary, any OS: git status/log/show/diff/branch, `ls -l`, `wc`, `grep -rn`, passing tests, install noise; on Claude Code a `PreToolUse` wrapper filters failed test/build runs too; skips commands already run through `rtk` |
| MCP/codebase-graph indexing | context-mode, [token-optimizer-mcp](https://github.com/ooples/token-optimizer-mcp) | ❌ stacks, orthogonal layer |
| CLAUDE.md dieting | [community guides](https://www.firecrawl.dev/blog/claude-code-token-efficiency) | ✅ `/puritanical-audit` flags bloated docs/config prose |

The prose rules follow [Laconic](https://github.com/yungSNAT/Laconic)'s plain prose rules for clarity; their effect on tokens has not been measured.

## FAQ

**Doesn't injecting a persona every turn cost tokens?**
Claude Code uses a ruleset at session start (~900 tokens) plus a ~50-token reminder per turn. Pi injects one persistent rules message only when project `AGENTS.md` does not already provide it; resume/reload does not duplicate it, and compaction restores it only if removed.

Worth reading the dissent before you take that on faith: [@enc0ded](https://github.com/enc0ded) measured 173 of their own sessions ([#2](https://github.com/JayPokale/Chisle/issues/2)) and found the injection overhead roughly cancelling the compressor's savings, because the ruleset was being re-sent on every resume and clear, not just at startup. That re-injection is fixed, which removes most of the overhead they measured. Their figures are for Chisle's earlier prose rules; nothing has measured the current ones, and on a one-line throwaway prompt the injected ruleset can still cost more than it saves.

**Can the output compressor eat a line I needed?**
Yes. If the marker gives a `Full output` path, search that file for the missing line before running the command again. Puritanical leaves `Read`, `Edit` and `Write` responses unchanged.

A line cut keeps the start and end. It can recover up to 12 error-like lines from the omitted middle. For plain logs it also keeps a location line immediately below an error where available. `12 error-like lines (limit)` means there may be more.

- A diff keeps file and hunk headers unless they take up more than half the cut.
- A grep result keeps the first match per file or group and counts the remaining matches. A numbered heading such as `123-file` starts a group after the blank line from `rg --heading`, or at the start if its number is at least the next row's number.
- Diff and grep summaries have a budget of 3,612 UTF-16 code units. Beyond it, recovery prioritises errors and the paths needed to place them.
- A JSON cut keeps keys outside the cut and the first and last items of long arrays.

Only byte-identical repeats in the same session qualify for deduplication. In Claude Code, Copilot CLI and OpenCode, text over 8,000 characters (or a lower `PURITANICAL_COMPRESS_MAX_CHARS`) never becomes a repeat marker, so a repeated cut keeps its recovery path. Claude Code and Pi forget earlier results when a session is compacted or resumed. Copilot CLI and OpenCode do not, so a marker there can refer to a result that compaction has removed. Set `PURITANICAL_COMPRESS_DEDUP=0` to turn repeat markers off. You can disable each stage separately, or set `PURITANICAL_COMPRESS=0` to disable compression. Report any unexpected loss in an issue.

**Should the star count worry me?**
Everyone starts at zero. Run `npx --allow-git=root github:yungSNAT/Puritanical --dry-run`, see what it'd do, decide. And if the receipts convinced you, [a star](https://github.com/yungSNAT/Puritanical/stargazers) is how the next person finds them, and it's also the only payment a zero-dep Apache-2.0 AND MIT tool will ever ask for.

→ [More FAQ](comparison.md)
