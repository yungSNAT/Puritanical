#!/usr/bin/env node
/* global module, process, require -- Node.js runtime */
// puritanical — PostToolUse hook: tool-output compression (the input axis).
//
// Prompt-side rules shrink what the agent WRITES; this shrinks what it READS.
// Oversized tool results (Bash dumps, subagent reports, web fetches) get their
// repetitive middle elided — head kept (command context), tail kept (results/
// errors), error-looking lines salvaged from the cut — and the trimmed version
// replaces what the model sees. Deterministic, zero LLM, zero network. Small
// outputs pass through untouched.
//
// Two harnesses call into this same core:
//   - Claude Code / Pi: `updatedToolOutput`, snake_case payload
//     (tool_name, tool_response, session_id, tool_use_id), gated behind the
//     /puritanical on/off flag file (see puritanical-config.js: getDefaultMode/readFlag).
//   - GitHub Copilot CLI: `modifiedResult.textResultForLlm`, camelCase flat
//     payload (toolName, toolResult.textResultForLlm, sessionId). Copilot has
//     no /puritanical-equivalent mode toggle (no UserPromptSubmit-driven flag), so
//     compression is always-on for Copilot once the hook is installed —
//     exactly like the static ruleset Copilot already gets unconditionally
//     (see README: "the always-on ruleset still ships to every other agent").
//     PURITANICAL_COMPRESS=0 is still honored as the one kill switch for both.
//
// Correctness guardrails (why this never touches Read/Edit/Write):
//   - Read output feeds later Edit old_string matching — eliding it makes the
//     model edit against text it never saw. Allowlist below, never a blocklist.
//   - Error lines in the elided middle are salvaged, capped, and kept verbatim.
//   - If compression doesn't shrink the output, the original is kept.
//   - Never throws: a broken hook must not break the tool pipeline.
//
// Two tiers, applied in order:
//   scrub  (output > 1k)  — strip ANSI escapes, minify pretty-printed JSON,
//                           collapse blank-line runs, collapse ≥4 identical
//                           consecutive lines to one + "[repeated N×]" (all
//                           lossless), and collapse ≥6 consecutive passing-test
//                           or progress lines to first 2 + count + last 1. The
//                           last drops only which tests passed; failures and
//                           error-like lines always break a run. Output with a
//                           patch hunk header loses only its ANSI escapes.
//   elide  (output > threshold) — head + tail + error salvage, as above.
// Plus dedup: a tool output byte-identical to that tool's immediately previous
// output is replaced by a short marker — the content is already in context.
//
// Compression follows the /puritanical flag for Claude/Pi (off → untouched); it is
// unconditional for Copilot (see above). Tunables via env, shared across all
// three harnesses:
//   PURITANICAL_COMPRESS=0                 — kill switch
//   PURITANICAL_COMPRESS_SCRUB=0           — disable the lossless scrub tier
//   PURITANICAL_COMPRESS_DEDUP=0           — disable duplicate-output markers
//   PURITANICAL_COMPRESS_MAX_CHARS         — outputs at/under this size are not elided
//   PURITANICAL_COMPRESS_HEAD_LINES        — lines kept from the top
//   PURITANICAL_COMPRESS_TAIL_LINES        — lines kept from the bottom
//   PURITANICAL_COMPRESS_TOOLS=Bash,Grep   — override the tool allowlist (both harnesses)
//   PURITANICAL_COMPRESS_SPILL=0           — elide without writing the recovery copy
//   PURITANICAL_COMPRESS_FILTERS=0         — disable command-aware filters
//
// Command-aware filters (puritanical-command-filters.js) run first, at any size,
// when the shell command is known: git hints, passing tests, install progress.
// On Claude Code, puritanical-run.js runs the same pipeline inside a PreToolUse
// wrapper so failed commands are filtered too (PURITANICAL_COMPRESS_WRAP).
//
// Savings accrue in <stateDir>/.puritanical-compress-stats.json for the statusline
// (Claude/Pi: <claudeDir>; Copilot: <copilotDir>, see puritanical-config.js).
// Elided originals spill to <stateDir>/puritanical-spill/ so the dropped middle can
// be grepped back instead of re-running the command; the newest 40 are kept.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { getClaudeDir, getCopilotDir, getOpencodeStateDir, readFlag, readRegularFile, getDefaultMode,
  secureDirectory, safeAtomicWrite } = require('./puritanical-config');
const { filterCommand, kindsFor } = require('./puritanical-command-filters');
const coreWasm = require('./puritanical-core-wasm.cjs');
const { unsafeToolName, boundForOpencode, scrub, containsCredential, compress } = coreWasm;

// One threshold. Env overrides all.
// These are the values the old 'full' level used — the default,
// and the only one the published benchmarks ever ran at.
const THRESHOLDS = { maxChars: 8000, headLines: 60, tailLines: 40 };

// Tools whose output is safe to elide. Read/Edit/Write are absent on purpose:
// their output feeds exact-match edits. mcp__* tools are allowed unless
// unsafeToolName() marks them as file or source readers.
const SAFE_TOOLS = ['Bash', 'PowerShell', 'Agent', 'WebFetch', 'WebSearch', 'Grep', 'Glob'];

// The correctness invariant, enforced rather than merely defaulted: these tools'
// output feeds later exact-match edits, so eliding it makes the model edit text
// it never saw. PURITANICAL_COMPRESS_TOOLS is an override for the *allowlist*, not a
// way to switch this off — the Pi extension (NEVER_COMPRESS) and the OpenCode
// path (UNSAFE_TOOLS_OPENCODE) have always checked it first, and this is the
// same guard for the Claude/Pi hook payloads.
const NEVER_COMPRESS = ['read', 'edit', 'write', 'multiedit', 'notebookedit', 'notebookread'];

// Copilot CLI's own runtime tool names (lowercase, no mcp__ prefix scheme).
// Same allowlist rule as SAFE_TOOLS: Copilot's Read/Edit/Write equivalents
// are `view`/`create`/`edit` and are deliberately absent here too.
const SAFE_TOOLS_COPILOT = ['bash', 'powershell', 'grep', 'glob', 'web_fetch', 'web_search', 'task'];
// Copilot's Read/Edit/Write family, hard-blocked for the same reason as
// NEVER_COMPRESS above — not merely absent from the allowlist.
const NEVER_COMPRESS_COPILOT = ['view', 'create', 'edit', 'str_replace', 'insert'];

function envToolList() {
  const raw = process.env.PURITANICAL_COMPRESS_TOOLS;
  return raw ? raw.split(',').map(s => s.trim()).filter(Boolean) : null;
}

function toolAllowed(name) {
  if (!name || typeof name !== 'string') return false;
  if (NEVER_COMPRESS.includes(name.toLowerCase()) || unsafeToolName(name)) return false;
  const override = envToolList();
  return (override || SAFE_TOOLS).includes(name) || (!override && name.startsWith('mcp__'));
}

// Same override semantics as toolAllowed, against Copilot's tool-name scheme.
function copilotToolAllowed(name) {
  if (!name || typeof name !== 'string') return false;
  if (NEVER_COMPRESS_COPILOT.includes(name.toLowerCase()) || unsafeToolName(name)) return false;
  return (envToolList() || SAFE_TOOLS_COPILOT).includes(name);
}

// OpenCode runtime tool names are lowercase (bash, grep, glob, webfetch, ...).
// MCP tools use `server_tool`, not Claude's mcp__ prefix; their names do not
// establish read-only safety, so they require explicit allowlisting.
// read/edit/write/patch are excluded on purpose: their output feeds exact-match
// edits, exactly as SAFE_TOOLS omits Read/Edit/Write.
const SAFE_TOOLS_OPENCODE = ['bash', 'shell', 'grep', 'glob', 'webfetch', 'websearch', 'list'];
const UNSAFE_TOOLS_OPENCODE = [
  'read', 'edit', 'write', 'patch', 'apply_patch', 'multiedit',
  'notebookedit', 'notebookread', 'notebook_write', 'notebook_edit',
  'create', 'str_replace', 'insert', 'todowrite', 'todoread',
];

function opencodeToolAllowed(name) {
  if (!name || typeof name !== 'string') return false;
  const lower = name.toLowerCase();
  // Source-bearing and mutating tools are never compressed, even via
  // PURITANICAL_COMPRESS_TOOLS: their output feeds exact-match edits, an invariant
  // INSTALL.md promises rather than an overridable default.
  if (UNSAFE_TOOLS_OPENCODE.includes(lower) || unsafeToolName(name)) return false;
  const override = envToolList();
  return override ? override.includes(name) : SAFE_TOOLS_OPENCODE.includes(lower);
}

// One OpenCode tool_result → replacement string, or null to keep the original.
// The plugin passes output.output (already a plain string), so no extractText/
// rebuild dance is needed — just gate on mode/kill-switch/allowlist and reuse
// the shared scrub+elide core. stateDir keeps spill/recovery beside OpenCode's
// config (PURITANICAL_STATE_DIR overrides, used by tests).
//
// Fires for the common case: outputs under OpenCode's own on-disk store limits
// (~50 KB / 2000 lines) arrive here FULL, both in tool.execute.after (whose
// mutation persists to the tool part's state.output) and again, request-time,
// in experimental.chat.messages.transform. Larger outputs arrive as OpenCode's
// notice plus a retained tail; the tail still compresses here.
function opencodeEligible(toolName, text, opts) {
  return opts.mode !== 'off' && process.env.PURITANICAL_COMPRESS !== '0' && opencodeToolAllowed(toolName) &&
    typeof text === 'string' && !!text;
}

// Scrub, then elide when there are more lines than head + tail keep.
function scrubAndElide(text, limits, spillPath) {
  let updated = text;
  if (updated.length > SCRUB_MIN && process.env.PURITANICAL_COMPRESS_SCRUB !== '0') updated = scrub(updated);
  if (updated.length > limits.maxChars && updated.split('\n').length > limits.headLines + limits.tailLines) {
    const elided = compress(updated, limits, spillPath);
    if (elided != null) updated = elided;
  }
  return updated;
}

function compressForOpencode(toolName, text, opts) {
  opts = opts || {};
  if (!opencodeEligible(toolName, text, opts)) return null;
  const stateDir = opts.stateDir || getOpencodeStateDir();
  const limits = limitsFor();
  const dup = dedupCheck(toolName, text, opts.sessionId, opts.callId, stateDir, true, uncut(text, limits));
  if (dup != null && dup.length < text.length) return dup;
  const filtered = commandFilter(opts.command, text);
  if (filtered == null && text.length <= SCRUB_MIN && text.length <= limits.maxChars) return null;
  const spillPath = text.length > limits.maxChars && toolName ? spill(text, toolName, stateDir, opts.sessionId) : null;
  const updated = boundForOpencode(scrubAndElide(filtered || text, limits, spillPath), spillPath, limits.maxChars);
  if (text.length > limits.maxChars) return updated;
  return text.length - updated.length >= MIN_WIN ? updated : null;
}

// Copilot CLI's postToolUse payload is flat and camelCase:
//   { sessionId, timestamp, cwd, toolName, toolArgs,
//     toolResult: { resultType: "success", textResultForLlm: string } }
// Detected structurally (no explicit "harness" field exists on either
// payload shape), by the presence of toolResult.textResultForLlm together
// with the camelCase toolName — Claude/Pi payloads use tool_name/tool_response
// and never carry this shape.
function isCopilotPayload(payload) {
  return !!(payload && typeof payload.toolName === 'string' &&
    payload.toolResult && typeof payload.toolResult.textResultForLlm === 'string');
}

function envInt(value, fallback) {
  const n = parseInt(value, 10);
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

function limitsFor() {
  const base = THRESHOLDS;
  return {
    maxChars: envInt(process.env.PURITANICAL_COMPRESS_MAX_CHARS, base.maxChars),
    headLines: envInt(process.env.PURITANICAL_COMPRESS_HEAD_LINES, base.headLines),
    tailLines: envInt(process.env.PURITANICAL_COMPRESS_TAIL_LINES, base.tailLines),
  };
}

// Pull a plain-text payload out of tool_response, whatever its shape.
// Also handles Copilot's already-flat textResultForLlm string unchanged.
function extractText(response) {
  if (response == null) return null;
  if (typeof response === 'string') return response;
  if (Array.isArray(response)) {
    const parts = response.map(b => (b && typeof b.text === 'string') ? b.text : extractText(b && b.content)).filter(Boolean);
    return parts.length ? parts.join('\n') : null;
  }
  if (typeof response === 'object') {
    const parts = [];
    let hasStringField = false;
    const { stdout, stderr, output, content, text, result } = response;
    for (const val of [stdout, stderr, output, content, text, result]) {
      if (typeof val === 'string') {
        hasStringField = true;
        if (val) parts.push(val);
      } else if (val && typeof val === 'object') { const t = extractText(val); if (t) parts.push(t); }
    }
    if (parts.length) return parts.join('\n');
    if (hasStringField) return null;
    try { return JSON.stringify(response); } catch { return null; }
  }
  return String(response);
}

// ── Tier 1: lossless scrub ───────────────────────────────────────────────────
const SCRUB_MIN = 1024;      // below this, not worth a hook round-trip
const MIN_WIN = 64;          // emit updated output only if it saves this much

// ── Dedup: identical to this tool's previous output ─────────────────────────
// A shared session does not imply a shared context.
function sameContext(payload) {
  return payload.agent_id == null && payload.agentId == null && payload.isSidechain !== true;
}

// Structured output can collapse distinct streams to the same text. Cuts need
// their recovery path.
function canRepeat(payload, response, limits) {
  return payload.truncated !== true && payload.stashed !== true && payload.persistedOutputPath == null &&
    payload.toolResult?.truncated !== true &&
    typeof response === 'string' && uncut(response, limits);
}

function uncut(text, limits) {
  return text.length <= Math.min(THRESHOLDS.maxChars, limits.maxChars);
}

const DEDUP_MIN = 2048;

function duplicateMarker(toolName, text, reference = 'previous') {
  return coreWasm.duplicateMarker(toolName, text, reference);
}

const DEDUP_SESSION_KEEP = 20;
const DEDUP_DIR = 'puritanical-dedup';
const MAX_STATE_BYTES = 1024 * 1024;

function safeReadText(p) {
  try {
    const text = readRegularFile(p, MAX_STATE_BYTES);
    return { text, unsafe: text === null };
  } catch (error) {
    return { text: null, unsafe: error.code !== 'ENOENT' };
  }
}

function readDedupFile(p) {
  const { text, unsafe } = safeReadText(p);
  if (text == null) return { state: null, unsafe };
  try { return { state: JSON.parse(text) || null, unsafe: false }; }
  catch { return { state: null, unsafe: false }; }
}

function dedupStateDir(stateDir) {
  const root = stateDir || getClaudeDir();
  const dir = path.join(root, DEDUP_DIR); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  return secureDirectory(dir, root) ? dir : null;
}

function writeDedupState(p, state, root) {
  if (!safeAtomicWrite(p, JSON.stringify(state), root)) throw new Error('unsafe dedup state path');
}

function pruneDedupSessions(dir) {
  try {
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- The dedup folder under the hook's state directory, verified by secureDirectory.
    const files = fs.readdirSync(dir) // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
      .filter(name => /^[a-f0-9]{64}\.json$/.test(name))
      .map(name => {
        const p = path.join(dir, name); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
        // eslint-disable-next-line security/detect-non-literal-fs-filename -- A hashed session file name inside the verified dedup folder; links are pruned, not followed.
        const st = fs.lstatSync(p); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
        return st.isFile() || st.isSymbolicLink() ? { p, t: st.mtimeMs } : null;
      })
      .filter(Boolean)
      .sort((a, b) => b.t - a.t || a.p.localeCompare(b.p));
    for (const file of files.slice(DEDUP_SESSION_KEEP)) {
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- Removes an old hashed session file from the verified dedup folder.
      try { fs.unlinkSync(file.p); } catch {} // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    }
  } catch {}
}

// `stateDir` defaults to getClaudeDir() so existing Claude/Pi callers keep
// their prior storage path. Copilot passes getCopilotDir(); OpenCode passes
// getOpencodeStateDir() and opts into per-session files for interleaved sessions.
const sha256 = (text) => crypto.createHash('sha256').update(text).digest('hex');

// This session's dedup state, reset when the file belongs to another session.
function sessionState(state, sessionId) {
  if (!state || state.session !== sessionId) state = { session: sessionId, tools: {} };
  if (!state.tools || typeof state.tools !== 'object' || Array.isArray(state.tools)) state.tools = {};
  return state;
}

// Store this tool's hash; true when it repeats the previous one.
//
// A second hook invocation for the SAME tool call is not the model seeing
// the output twice. That happens whenever this hook is registered more than
// once (plugin manifest + a leftover settings.json entry), because both
// copies share this state file: copy A stores the hash, copy B matches it
// and reports first-seen output as a duplicate of itself. Old string-valued
// entries read through `rec`, so an existing state file needs no migration,
// and a payload with no tool_use_id keeps today's exact behaviour.
function recordToolHash(tools, toolName, hash, toolUseId) {
  const prev = Object.getOwnPropertyDescriptor(tools, toolName)?.value;
  const rec = (prev && typeof prev === 'object') ? prev : { hash: prev, id: null };
  const sameCall = !!(toolUseId && rec.id && rec.id === toolUseId);
  Object.defineProperty(tools, toolName, {
    value: { hash, id: toolUseId || rec.id || null },
    enumerable: true, writable: true, configurable: true,
  });
  return rec.hash === hash && !sameCall;
}

// Forget the previous hash unless `hash` equals it; true when it was forgotten.
function forgetOtherHash(tools, toolName, hash) {
  const prev = Object.getOwnPropertyDescriptor(tools, toolName)?.value;
  return prev != null && (prev.hash ?? prev) !== hash && Reflect.deleteProperty(tools, toolName);
}

// A result that cannot repeat is still the tool's previous one, so it ends an
// earlier repeat.
function dedupCheck(toolName, text, sessionId, toolUseId, stateDir, perSession, repeatable) {
  if (process.env.PURITANICAL_COMPRESS_DEDUP === '0') return null;
  if (!sessionId || typeof sessionId !== 'string') return null;
  if (text.length < DEDUP_MIN) return null;
  try {
    const dir = perSession ? dedupStateDir(stateDir) : stateDir || getClaudeDir();
    if (!dir) return null;
    const p = path.join(dir, perSession ? sha256(sessionId) + '.json' : '.puritanical-compress-last.json'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    const loaded = readDedupFile(p);
    if (loaded.unsafe) return null;
    const state = sessionState(loaded.state, sessionId);
    const hash = sha256(text);
    if (!repeatable) {
      if (forgetOtherHash(state.tools, toolName, hash)) writeDedupState(p, state, stateDir || getClaudeDir());
      return null;
    }
    const dup = recordToolHash(state.tools, toolName, hash, toolUseId);
    writeDedupState(p, state, stateDir || getClaudeDir());
    if (perSession) pruneDedupSessions(dir);
    return dup ? duplicateMarker(toolName, text) : null;
  } catch { return null; }
}

// ── recoverable elision ─────────────────────────────────────────────────────
// Elision used to destroy the middle. If the agent then needed a line from it,
// its only recourse was re-running the command: more expensive than the elision
// saved, and wrong outright when the command is not idempotent (a test run, a
// build, `git log` at a moment in time). So the full text spills to disk first
// and the marker carries the path. Recovery becomes a targeted grep instead of
// a re-run. Best-effort throughout: if the spill fails, the elision still
// happens, it just loses the escape hatch.
const SPILL_DIR = 'puritanical-spill';
const SPILL_KEEP = 40;
const SPILL_MAX_AGE_MS = 24 * 60 * 60 * 1000;
const SPILL_MAX_BYTES = 16 * 1024 * 1024;
const SPILL_FILE_RE = /^[A-Za-z0-9_-]+-[0-9a-f]{12}\.txt$/;
const SESSION_SPILL_RE = /^\.session-[0-9a-f]{12}\.json$/;

function spillDir(stateDir) {
  return path.join(stateDir || getClaudeDir(), SPILL_DIR); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
}

function sessionSpillFileName(sessionId) {
  return `.session-${sha256(sessionId).slice(0, 12)}.json`;
}

function readSessionSpillList(p) {
  const { text, unsafe } = safeReadText(p);
  if (unsafe || text == null) return [];
  try {
    const parsed = JSON.parse(text);
    return Array.isArray(parsed) ? parsed.filter(n => typeof n === 'string' && SPILL_FILE_RE.test(n)) : [];
  } catch { return []; }
}

const cmpAscii = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

function recordSessionSpill(dir, root, sessionId, fileName) {
  if (!sessionId || typeof sessionId !== 'string') return null;
  const sessionFile = sessionSpillFileName(sessionId);
  const p = path.join(dir, sessionFile); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  const list = readSessionSpillList(p);
  if (!list.includes(fileName)) {
    list.push(fileName);
    list.sort(cmpAscii);
  }
  return safeAtomicWrite(p, JSON.stringify(list), root) ? sessionFile : null;
}

function scanSpillDir(dir, keep) {
  const texts = [];
  const sessions = [];
  const keptNames = new Set();
  let keptCount = 0;
  let keptBytes = 0;
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- The puritanical-spill folder under the hook's state directory, verified by secureDirectory.
  for (const name of fs.readdirSync(dir)) { // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    const isTxt = name.endsWith('.txt');
    const isSess = !isTxt && SESSION_SPILL_RE.test(name);
    if (!isTxt && !isSess) continue;
    const p = path.join(dir, name); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Regular spill or session-index entry inside the verified spill folder; links are skipped.
    let st; try { st = fs.lstatSync(p); } catch { continue; } // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    if (!st.isFile() || st.isSymbolicLink()) continue;
    if (isSess) { sessions.push({ name, p, t: st.mtimeMs }); continue; }
    if (keep && name === keep) {
      keptCount += 1;
      keptBytes += st.size;
      keptNames.add(name);
    } else {
      texts.push({ name, p, t: st.mtimeMs, size: st.size });
    }
  }
  return { texts, sessions, keptNames, keptCount, keptBytes };
}

function pruneStaleSessions(sessions, keepSession, keptNames, now, maxAgeMs) {
  for (const s of sessions) {
    if (keepSession && s.name === keepSession) continue;
    const stale = now - s.t > maxAgeMs || !readSessionSpillList(s.p).some(n => keptNames.has(n));
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Removes a stale session spill index inside the verified spill folder.
    if (stale) { try { fs.unlinkSync(s.p); } catch {} } // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  }
}

// Keep the spill directory bounded by age (24 h), total byte size (16 MiB)
// and file count (40), always retaining the just-written `keep` file.
function pruneSpill(dir, opts = {}) {
  try {
    const keep = opts.keep || null;
    const keepSession = opts.keepSession || null;
    const now = typeof opts.now === 'number' ? opts.now : Date.now();
    const maxAgeMs = typeof opts.maxAgeMs === 'number' ? opts.maxAgeMs : SPILL_MAX_AGE_MS;
    const maxBytes = typeof opts.maxBytes === 'number' ? opts.maxBytes : SPILL_MAX_BYTES;
    const maxCount = typeof opts.maxCount === 'number' ? opts.maxCount : SPILL_KEEP;
    const scan = scanSpillDir(dir, keep);
    scan.texts.sort((a, b) => b.t - a.t || cmpAscii(a.name, b.name));
    for (const f of scan.texts) {
      const within = now - f.t <= maxAgeMs && scan.keptCount < maxCount && scan.keptBytes + f.size <= maxBytes;
      if (within) {
        scan.keptCount += 1;
        scan.keptBytes += f.size;
        scan.keptNames.add(f.name);
      } else {
        // eslint-disable-next-line security/detect-non-literal-fs-filename -- Removes an expired or over-budget regular spill file from the verified spill folder.
        try { fs.unlinkSync(f.p); } catch {} // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
      }
    }
    pruneStaleSessions(scan.sessions, keepSession, scan.keptNames, now, maxAgeMs);
  } catch {}
}

function collectReferencedSpills(dir) {
  const referenced = new Set();
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- Scans remaining session indexes inside the verified spill folder.
  for (const name of fs.readdirSync(dir)) { // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    if (!SESSION_SPILL_RE.test(name)) continue;
    for (const ref of readSessionSpillList(path.join(dir, name))) referenced.add(ref); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  }
  return referenced;
}

function unlinkOwnedSpills(dir, owned, referenced) {
  for (const name of owned) {
    if (referenced.has(name)) continue;
    const p = path.join(dir, name); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    try {
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- Unlinks a regular spill file owned solely by the ended session.
      const st = fs.lstatSync(p); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- Unlinks a regular spill file owned solely by the ended session.
      if (st.isFile() && !st.isSymbolicLink()) fs.unlinkSync(p); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    } catch {}
  }
}

// Removes spill files owned exclusively by `sessionId` and prunes expired or
// over-budget spills left behind by ended or crashed sessions.
function clearSessionSpills(stateDir, sessionId, opts = {}) {
  try {
    const root = stateDir || getClaudeDir();
    const dir = spillDir(stateDir);
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Checks whether the spill folder exists without creating it on session end.
    try { fs.lstatSync(dir); } catch { return; } // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    if (!secureDirectory(dir, root)) return;
    if (sessionId && typeof sessionId === 'string') {
      const targetPath = path.join(dir, sessionSpillFileName(sessionId)); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
      const owned = readSessionSpillList(targetPath);
      // eslint-disable-next-line security/detect-non-literal-fs-filename -- Removes this session's own spill index inside the verified spill folder.
      try { fs.unlinkSync(targetPath); } catch {} // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
      if (owned.length) unlinkOwnedSpills(dir, owned, collectReferencedSpills(dir));
    }
    pruneSpill(dir, opts);
  } catch {}
}

function spill(text, toolName, stateDir, sessionId) {
  if (process.env.PURITANICAL_COMPRESS_SPILL === '0' || containsCredential(text)) return null;
  try {
    const root = stateDir || getClaudeDir();
    const dir = spillDir(stateDir);
    if (!secureDirectory(dir, root)) return null;
    const hash = sha256(text).slice(0, 12);
    const safeTool = String(toolName || 'tool').replace(/[^A-Za-z0-9_-]/g, '') || 'tool';
    const fileName = `${safeTool}-${hash}.txt`;
    const file = path.join(dir, fileName); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    // Same hash → same content (atomic writes never leave a partial file), so
    // an existing regular file is reused. Re-reading to compare would also
    // fail on lone surrogates, which UTF-8 cannot round-trip.
    let st = null;
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Spill file named from a sanitised tool name and content hash in the verified spill folder.
    try { st = fs.lstatSync(file); } catch (e) { if (e.code !== 'ENOENT') return null; } // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    if (st ? st.isSymbolicLink() || !st.isFile() : !safeAtomicWrite(file, text, root)) return null;
    const keepSession = recordSessionSpill(dir, root, sessionId, fileName);
    pruneSpill(dir, { keep: fileName, keepSession });
    return file;
  } catch { return null; }
}

// Best-effort savings ledger. Races between parallel tool calls can drop a
// count — stats only, never worth a lock file.
function recordSavings(saved, stateDir) {
  try {
    const root = stateDir || getClaudeDir();
    if (!secureDirectory(root, root)) return;
    const p = path.join(root, '.puritanical-compress-stats.json'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    const current = safeReadText(p);
    if (current.unsafe) return;
    let stats = { savedChars: 0, events: 0 };
    try {
      const parsed = JSON.parse(current.text);
      if (parsed && Number.isFinite(parsed.savedChars) && Number.isFinite(parsed.events)) stats = parsed;
    } catch {}
    stats.savedChars += saved;
    stats.events += 1;
    safeAtomicWrite(p, JSON.stringify(stats), root);
  } catch {}
}

// Scrub + elide on plain text → transformed text, or null if no meaningful
// win. Stateless (aside from the spill side-effect) — this is what the
// replay benchmark measures for Claude/Pi.
function commandFilter(command, text) {
  return process.env.PURITANICAL_COMPRESS_FILTERS === '0' ? null : filterCommand(command, text);
}

// Copilot sends toolArgs as an object or a JSON string; Claude/Pi/OpenCode as objects.
function commandOf(args) {
  if (typeof args === 'string') { try { args = JSON.parse(args); } catch { return null; } }
  return args && typeof args.command === 'string' ? args.command : null;
}

// A PowerShell command goes to the Bash command classifier only when it is one
// line of printable ASCII that both shells split into the same words and
// statements; a wrong filter loses lines, so anything else keeps its command
// filter off (the generic tiers still apply). Each part, in order:
// - a newline, control or non-ASCII character (multi-line input, curly quotes);
// - a character with a PowerShell-only meaning: ` (escape), # and <# (comments),
//   @ (splat, array, hashtable, here-string), () and {} (subexpressions,
//   script blocks), < (reserved) and , (array arguments);
// - \" (literal in PowerShell, an escape in Bash) and --% (stop parsing);
// - & or | outside &&, || and >& (call operator, background job, pipeline);
// - a statement opening with a Bash-only prefix: leading redirection
//   (such as `2>&1 git status` or `>out git status`), NAME=value or a
//   runner word the classifier skips;
// - `ls`, an alias of Get-ChildItem, which never prints `ls -l` output.
function powershellCommand(command) {
  if (typeof command !== 'string') return null;
  if (/[^\t\x20-\x7e]|[`#@(){}<,]|\\"|--%/.test(command)
    || /[&|]/.test(command.replace(/&&|\|\||>&/g, ''))
    || /(?:^|[;&|])\s*(?:(?:\d*|[&*])>|[A-Za-z_]\w*=|(?:env|sudo|time|command|exec|nice)\s)/.test(command)) return null;
  const kinds = kindsFor(command);
  return kinds && kinds.has('ls') ? null : command;
}

function transform(text, limits, toolName, stateDir, command, sessionId) {
  if (!text) return null;
  const shell = String(toolName).toLowerCase() === 'powershell' ? powershellCommand(command) : command;
  let t = commandFilter(shell, text) || text;
  if (t === text && text.length <= SCRUB_MIN) return null;
  // A command filter's win counts at any size; MIN_WIN gates the generic tiers.
  const filtered = t.length < text.length;
  if (t.length > SCRUB_MIN && process.env.PURITANICAL_COMPRESS_SCRUB !== '0') t = scrub(t);
  if (t.length > limits.maxChars) {
    const elided = compress(t, limits, toolName ? spill(text, toolName, stateDir, sessionId) : null);
    if (elided != null) t = elided;
  }
  return text.length - t.length >= MIN_WIN || (filtered && t.length < text.length) ? t : null;
}

// Put the compressed text back into the ORIGINAL response shape.
//
// Claude Code validates updatedToolOutput against the tool's own output schema
// before applying it. Bash results are objects ({stdout, stderr, ...}), so
// handing back a bare string is rejected on every call — the hook appears to
// work, logs savings, and the model still receives the full output. Returning
// null (skip) is always safer than emitting a shape the harness will refuse.
// Reported with the transcript evidence by @sovdchains (#3).
//
// Not used for Copilot: its toolResult.textResultForLlm is already a flat
// string, so main() builds { modifiedResult: { textResultForLlm } } directly
// and never calls this function for a Copilot-shaped payload.
function rebuildResponse(response, updated) {
  if (response == null || typeof response === 'string') return updated;
  if (typeof response === 'object' && !Array.isArray(response)) {
    const { stdout, output, content, text, result } = response;
    const hasStderr = typeof response.stderr === 'string' && response.stderr.length > 0;
    for (const [key, val] of [['stdout', stdout], ['output', output], ['content', content], ['text', text], ['result', result]]) {
      if (typeof val === 'string' && (val.length > 0 || (key === 'stdout' && hasStderr))) {
        const out = { ...response, [key]: updated };
        // extractText already folded stderr into the compressed text; leaving
        // the original stderr in place would duplicate it.
        if (key === 'stdout' && typeof response.stderr === 'string') out.stderr = '';
        return out;
      }
    }
  }
  // Unrecognized shape (e.g. MCP content-block arrays). Skip rather than guess:
  // a wrong shape is silently rejected, which is the bug this function fixes.
  return null;
}

// Full pipeline on one hook payload → updated output string, or null to keep
// the original. Pure given (payload, mode, env) except dedup/spill/stats state.
// Copilot follows the default mode (getDefaultMode()) rather than a flag file.
function processPayload(payload, mode) {
  if (!payload || typeof payload !== 'object') return null;
  if (!mode || mode === 'off') return null;
  if (process.env.PURITANICAL_COMPRESS === '0') return null;

  if (isCopilotPayload(payload)) {
    const toolName = payload.toolName;
    if (!copilotToolAllowed(toolName)) return null;
    const text = payload.toolResult.textResultForLlm;
    if (!text) return null;
    const stateDir = getCopilotDir();
    const limits = limitsFor();
    const dup = sameContext(payload)
      ? dedupCheck(toolName, text, payload.sessionId, null, stateDir, false, canRepeat(payload, text, limits)) : null;
    if (dup != null && dup.length < text.length) return dup;
    return transform(text, limits, toolName, stateDir, commandOf(payload.toolArgs), payload.sessionId);
  }

  if (!toolAllowed(payload.tool_name)) return null;
  const response = payload.tool_response ?? payload.tool_output;
  const text = extractText(response);
  if (!text) return null;
  const limits = limitsFor();
  const dir = getClaudeDir();
  const dup = sameContext(payload)
    ? dedupCheck(payload.tool_name, text, payload.session_id, payload.tool_use_id, dir, false, canRepeat(payload, response, limits)) : null;
  if (dup != null && dup.length < text.length) return dup;
  return transform(text, limits, payload.tool_name, dir, commandOf(payload.tool_input), payload.session_id);
}

function main() {
  let input = '';
  process.stdin.on('data', chunk => { input += chunk; });
  process.stdin.on('end', () => {
    try {
      const payload = JSON.parse(input.replace(/^\uFEFF/, ''));
      const copilot = isCopilotPayload(payload);

      // Copilot has no /puritanical mode-toggle mechanism (no UserPromptSubmit
      // hook wired for it yet, so there is nothing to flip a flag file with):
      // it follows the default mode (PURITANICAL_DEFAULT_MODE or the shared
      // config, 'on' when unset), like OpenCode. Claude/Pi keep reading the
      // real flag file exactly as before.
      const mode = copilot ? getDefaultMode() : readFlag(path.join(getClaudeDir(), '.puritanical-active'));

      const updated = processPayload(payload, mode);
      if (updated == null) return;

      if (copilot) {
        const original = payload.toolResult.textResultForLlm;
        recordSavings(original.length - updated.length, getCopilotDir());
        // Echo back the result type we were handed. Hard-coding 'success'
        // would relabel a failed tool call as a successful one on its way to
        // the model — the compressor only ever rewrites text, never status.
        const resultType = payload.toolResult.resultType || 'success';
        process.stdout.write(JSON.stringify({
          modifiedResult: { resultType, textResultForLlm: updated },
        }));
        return;
      }

      const response = payload.tool_response != null ? payload.tool_response : payload.tool_output;
      const rebuilt = rebuildResponse(response, updated);
      // Shape we can't safely rebuild — emit nothing and count nothing.
      if (rebuilt == null) return;
      const original = extractText(response);
      // Only after we know a replacement is actually going out, so the stats
      // file stops crediting savings the harness never applied.
      recordSavings(original.length - updated.length, getClaudeDir());
      process.stdout.write(JSON.stringify({
        hookSpecificOutput: {
          hookEventName: 'PostToolUse',
          updatedToolOutput: rebuilt,
        },
      }));
    } catch {} // silent — never break the tool pipeline
  });
}

if (require.main === module) main();

module.exports = {
  extractText, rebuildResponse, scrub, compress, transform, limitsFor, envToolList, toolAllowed, processPayload, commandOf,
  duplicateMarker, THRESHOLDS, SAFE_TOOLS, NEVER_COMPRESS, unsafeToolName, containsCredential,
  isCopilotPayload, copilotToolAllowed, SAFE_TOOLS_COPILOT, NEVER_COMPRESS_COPILOT,
  // OpenCode-specific additions (plugin uses tool.execute.after +
  // experimental.chat.messages.transform):
  opencodeToolAllowed, compressForOpencode, SAFE_TOOLS_OPENCODE, UNSAFE_TOOLS_OPENCODE,
  boundForOpencode, recordSavings, spill, pruneSpill, clearSessionSpills,
  SPILL_KEEP, SPILL_MAX_AGE_MS, SPILL_MAX_BYTES,
};
