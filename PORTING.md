# Porting notes and language choices

Puritanical runs its hot-path compression, command filtering and wrapped command execution in native Rust whilst keeping thin host adapters, the portable installer and offline marketplace fallbacks in JavaScript and shell scripts.

## Rust components

| Component | Crate | Replaces / powers |
| --- | --- | --- |
| Pure compressor, command filters, credential scanner, deduplication markers and section filters | `core/` (`puritanical-core`) | Shared native library for `tools/` and `hooks/puritanical-core.wasm` for JavaScript fallbacks |
| Native hot-path hooks (`puritanical-tools hook compress-output`, `puritanical-tools hook run`), shared config, symlink/reparse-safe I/O, benchmark runners, grader, rule generator, README art generator, pruner and MCP server | `tools/` (`puritanical-tools`) | Replaces per-invocation Node and WASM startup on the hot paths of `hooks/puritanical-compress-output.js`, `hooks/puritanical-run.js` and `hooks/puritanical-config.js` |

Measured across 50 cold-start runs, the native `puritanical-tools hook` commands cut median latency by 6.56x to 8.82x (7.38x to 16.83x at p95) over the Node and WASM launchers whilst maintaining byte-for-byte differential parity.

## Parity contract

The native hooks preserve the JavaScript runtime's observable contract:

- UTF-16 code-unit length accounting, surrogate-pair slicing, escaped lone-surrogate preservation and raw-byte spill output.
- Environment variable precedence (`PURITANICAL_*` always overrides legacy `CHISLE_*`, case-insensitive on Windows), UTF-8 BOM stripping on flag and JSON inputs and JavaScript truthiness for `IsDaemon`.
- POSIX shell quoting, merged-stream detection, signal forwarding, exact child exit codes (including non-zero Windows exit codes whose low byte is zero) and `126`/`127` spawn diagnostics.
- Symlink-safe and reparse-point-safe bounded reads and atomic private writes across POSIX and Windows. On POSIX, missing state subdirectories are created via open directory descriptors with `O_NOFOLLOW` and pruning unlinks through `unlinkat`. On Windows, each descendant segment is validated with `symlink_metadata` before non-recursive creation; handle-relative Windows directory creation remains a separate follow-up.

## Native hook wiring

The installer supports opting into an explicit, locally trusted native `puritanical-tools` binary on Linux, macOS and Windows through `PURITANICAL_BIN` (with optional SHA-256 verification via `PURITANICAL_BIN_SHA256`):

- Before modifying any agent configuration, the installer rejects relative paths, control characters, UNC paths, final symlinks and directories with unsafe ownership, permissions or ACLs (re-validating the canonical path after `realpath`). On Linux it walks every ancestor directory to `/` requiring owner uid or root and no group or other write bits (rejecting sticky shared directories such as `/tmp`; Linux POSIX.1e ACL masks are bounded by the group mode bits). On macOS it also inspects `/bin/ls -lde` on the binary and every ancestor directory, allowing only explicit `deny` ACEs (such as Apple's default `group:everyone deny delete`) whilst rejecting any `allow` ACE even when extended attributes (`@`) hide `+`. On Windows it rejects reparse points and inspects locale-independent SID DACLs on the binary and every ancestor to the drive root (exempting the stock drive-root `CreateDirectories` bit only beneath system-owned roots such as `C:\Users` or `C:\Program Files`, preventing vacated-path hijacking directly under `C:\`). When `PURITANICAL_BIN_SHA256` is set, it hashes the opened file descriptor before probing.
- A compatibility probe confirms the binary answers `hook compress-output`, `hook run` and `hook run --antigravity` cleanly before storing its canonical path in agent settings. Runtime hooks never consult `PATH` or `PURITANICAL_BIN` to resolve the native binary.
- Standalone Claude Code (`PreToolUse` and `PostToolUse` on Linux, macOS and Windows), Copilot CLI (`bash` on POSIX, `powershell` on Windows) and Antigravity (`PreToolUse` on POSIX) check that the stored canonical binary is still a regular, non-link file (and executable on POSIX) before invoking it. If the binary disappears, is replaced by a link or loses execute permission on POSIX, the wrapper falls back to the bundled JavaScript hook. Once native execution starts, its stdout, stderr and exit status are final; the wrapper never retries through Node.
- Fallback script paths stay embedded in installer-managed commands so `--uninstall`, repeat installs with `PURITANICAL_BIN` and `--force` rollbacks to JavaScript recognise and update or remove only Puritanical's entries whilst preserving custom hooks and foreign settings.
- Automatic release binary acquisition is deferred until authenticated release metadata and pinned GitHub build-provenance attestation verification are wired into the bootstrap path.

## Retained non-Rust code (Constraints 1 to 4)

Every maintained non-Rust component remains outside Rust for one of the 4 recognised engineering constraints:

1. **Constraint 1: Host API requires another language:**
   - `pi-extension/` (`index.js`, `index.cjs`): Pi loads JavaScript extension modules directly into its host process.
   - `.opencode/plugins/` and `.opencode/plugins-v2/`: OpenCode loads ESM/CommonJS plugin modules in-process.
   - `hooks/puritanical-statusline.sh`, `hooks/puritanical-statusline.ps1` and `hooks/puritanical-run.ps1`: host-invoked shell and PowerShell entrypoints for status-line rendering and Windows zero-Node fast exit.
   - `benchmarks/terminal-bench/chisle_agent.py` and `benchmarks/quality/grade-cell.js`: host benchmark harness adapters that implement Terminal-Bench's Python agent interface and Node cell runner respectively.
2. **Constraint 2: Platform or shell boundary lacks a native substitute:**
   - POSIX `sh` and Windows PowerShell existence/reparse guards embedded in agent hook commands (`bin/lib/native-hooks.js`) must execute in the host's configured shell before the native binary starts so a missing or replaced executable still fails open to the JavaScript hook.
   - `.github/scripts/detect-docs-only.sh` and `benchmarks/terminal-bench/run.sh`: CI workflow change-detection and shell container orchestration boundaries.
3. **Constraint 3: Must run build-free without a Rust toolchain:**
   - `bin/install.js` and `bin/lib/*.js`: the portable `npx` / Node installer runs directly from npm or a Git checkout on machines without Cargo or a prebuilt binary.
   - `hooks/*.js`, `hooks/puritanical-core-wasm.cjs` and `hooks/puritanical-core.wasm`: marketplace and offline installs load directly from repository checkouts without running an installer or downloading native executables.
   - `install.sh` and `install.ps1`: zero-dependency curl and PowerShell bootstrap scripts.
4. **Constraint 4: Recorded architectural decision:**
   - Thin JavaScript hook shims and the JavaScript test suite (`tests/*.js`) are deliberately retained alongside the Rust tests to keep offline marketplace fallback viable, preserve installer regression coverage and enforce continuous byte-for-byte differential parity between Node and Rust.
