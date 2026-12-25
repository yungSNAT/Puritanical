#!/usr/bin/env node
/* global __filename, Buffer, module, process, require -- Node.js runtime */
// puritanical — run a command and filter its output before Claude Code sees it.
//
// Claude Code hands a failed Bash call (exit != 0) to PostToolUseFailure,
// which cannot rewrite output, so puritanical-compress-output.js only ever filters
// successful runs. This file closes that gap the way RTK
// (https://github.com/rtk-ai/rtk) does, rewriting the command in a PreToolUse
// hook, but with no binary:
//
//   PreToolUse hook (no args, payload on stdin): rewrites test/build/install
//     segments of a Bash command to run through this file:
//       cd app && npm test  →  cd app && node .../puritanical-run.js -- npm test
//   Runner (`-- cmd args...`): runs the command, buffers stdout and stderr,
//     filters each like the PostToolUse hook would, writes them back and
//     exits with the command's own status.
//
// Claude Code checks permission rules against the rewritten command, so a
// rewrite could dodge a deny rule or trip a prompt an allow rule used to
// skip. Hence: only in bypassPermissions mode (PURITANICAL_COMPRESS_WRAP=1 opts in
// for every mode, =0 turns it off), and never for a program any deny/ask Bash
// rule names. Not on Windows. Anything it cannot parse is left as written.
//
// Antigravity (`--antigravity`, payload on stdin): the same rewrite for its
// PreToolUse hook. See antigravityAnswer().

const fs = require('fs');
const os = require('os');
// Signal name → number, for the 128 + n exit status of a killed child.
const SIGNALS = new Map(Object.entries(os.constants.signals));
const path = require('path');
const { spawn } = require('child_process');
const { wrappable, envAssignEnd } = require('./puritanical-command-filters');

const SKIP_FIRST = new Set(['sudo', 'doas', 'time', 'command', 'exec', 'nice', 'nohup', 'timeout', 'builtin',
  'noglob', 'stdbuf', 'eval', 'source', '.', '!']);

const quote = (s) => (/^[\w@%+=:,./-]+$/.test(s) ? s : `'${s.replace(/'/g, `'\\''`)}'`);

const ABORT = -1;

// Escapes and expansions, live outside quotes and inside double quotes: the
// index to resume from, ABORT for command substitution or an unclosed `${`,
// null when `cmd[i]` starts neither.
function expansionEnd(cmd, i) {
  const c = cmd.charAt(i);
  if (c === '\\') return i + 1;
  if (c === '$' && cmd[i + 1] === '{') { const e = cmd.indexOf('}', i); return e < 0 ? ABORT : e; }
  if (c === '`' || (c === '$' && cmd[i + 1] === '(')) return ABORT;
  return null;
}

// Subshells, groups, heredocs and comments.
function unsupportedAt(cmd, i) {
  const c = cmd.charAt(i);
  return '(){}'.includes(c) || (c === '<' && cmd[i + 1] === '<') || (c === '#' && (i === 0 || /\s/.test(cmd[i - 1])));
}

// Length of an unquoted && || ; or newline at i, 0 for none, ABORT for a
// background job or `|&`. `>&` and `&>` redirects are not separators.
function separatorAt(cmd, i) {
  const c = cmd.charAt(i);
  const next = cmd[i + 1];
  if ((c === '&' && next === '&') || (c === '|' && next === '|')) return 2;
  if (c === ';' || c === '\n') return 1;
  if (c === '&') return cmd[i - 1] === '>' || next === '>' ? 0 : ABORT;
  return c === '|' && next === '&' ? ABORT : 0;
}

// Top-level segments of a command as [start, end) offsets, split on && || ;
// and newlines. null for anything we will not rewrite safely: command
// substitution, subshells, groups, heredocs, background jobs, comments.
function segments(cmd) {
  const segs = [];
  let start = 0;
  let q = null;
  for (let i = 0; i < cmd.length; i++) {
    const c = cmd.charAt(i);
    if (q === "'") { if (c === "'") q = null; continue; }
    const skip = expansionEnd(cmd, i);
    if (skip === ABORT) return null;
    if (skip !== null) { i = skip; continue; }
    if (q === '"') { if (c === '"') q = null; continue; }
    if (c === "'" || c === '"') { q = c; continue; }
    if (unsupportedAt(cmd, i)) return null;
    const op = separatorAt(cmd, i);
    if (op === ABORT) return null;
    if (op) { segs.push([start, i]); start = i + op; i += op - 1; }
  }
  if (q) return null;
  segs.push([start, cmd.length]);
  return segs;
}

// Words for the deny/ask guard, from a rule or a command alike: quotes and
// backslashes dropped, split at whitespace and at shell operators, so a rule
// word stays one whether written next to a `|` or `>` or quoted.
const guardWords = (s) => s.replace(/["'\\]/g, '').split(/[\s|&;<>()`]+/).filter(Boolean);

// Prefix every wrappable segment with the runner; null when nothing changes.
// `guarded` holds programs named by deny/ask rules ('*' = all of them).
// segments() does not read `$'...'` quoting, so a command holding one is left alone.
function rewriteCommand(cmd, prefix, guarded = new Set()) {
  if (typeof cmd !== 'string' || !cmd.trim() || guarded.has('*') || cmd.includes(prefix.trim()) || cmd.includes("$'")) return null;
  const segs = segments(cmd);
  if (!segs) return null;
  let out = '';
  let last = -1;
  for (const [a, b] of segs) {
    const text = cmd.slice(a, b);
    const at = envAssignEnd(text, text.length - text.trimStart().length);
    const program = text.slice(at).split(/\s+/)[0];
    // Leading assignments count for the guard too: a rule may name one. While a
    // rule guards anything, a quoted or escaped program word or assignment is
    // left alone: the shell reads it as a word the rule may name.
    if (SKIP_FIRST.has(program) || guardWords(text).some(w => guarded.has(w)) || (guarded.size && /["'\\]/.test(text.slice(0, at) + program)) || !wrappable(text)) continue;
    out += cmd.slice(Math.max(last, 0), a + at) + prefix;
    last = a + at;
  }
  return last < 0 ? null : out + cmd.slice(last);
}

function addClaudeBashRules(perms, out) {
  if (!perms || typeof perms !== 'object') return;
  for (const rule of [].concat(perms.deny || [], perms.ask || [])) {
    if (typeof rule !== 'string') continue;
    const m = rule === 'Bash' ? [rule] : rule.match(/^Bash\((.*)\)$/);
    if (!m) continue;
    const word = guardWords((m[1] || '').split(':')[0])[0];
    out.add(!word || word.includes('*') ? '*' : word);
  }
}

// Programs named by deny/ask Bash rules in every settings file Claude Code
// might read for this cwd. Over-matching only means we wrap less; an existing
// file that cannot be read or parsed fails closed with '*'.
function collectClaudeBashRules(file, out, readSettingsText) {
  let raw;
  try { raw = readSettingsText(file); } catch (e) {
    if (!e || (e.code !== 'ENOENT' && e.code !== 'ENOTDIR')) out.add('*');
    return;
  }
  if (raw == null) { out.add('*'); return; }
  let parsed;
  try { parsed = JSON.parse(raw); } catch { out.add('*'); return; }
  addClaudeBashRules(parsed && typeof parsed === 'object' ? parsed.permissions : null, out);
}

function pushAncestorSettings(start, files, seen) {
  for (let d = start; d; d = path.dirname(d) === d ? null : path.dirname(d)) { // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    for (const name of ['settings.json', 'settings.local.json']) {
      const candidate = path.join(d, '.claude', name); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
      if (!seen.has(candidate)) { seen.add(candidate); files.push(candidate); }
    }
  }
}

function guardedPrograms(cwd, claudeDir) {
  const { readSettingsText } = require('./puritanical-config');
  const files = [path.join(claudeDir, 'settings.json'), '/etc/claude-code/managed-settings.json', // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    '/Library/Application Support/ClaudeCode/managed-settings.json'];
  const seen = new Set(files);
  if (cwd) {
    pushAncestorSettings(path.resolve(cwd), files, seen); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Resolve logical cwd symlinks to match Rust canonical ancestor discovery.
    try { pushAncestorSettings(fs.realpathSync(cwd), files, seen); } catch {} // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  }
  const out = new Set();
  for (const f of files) collectClaudeBashRules(f, out, readSettingsText);
  return out;
}

// Opt-in guard (PURITANICAL_GUARD_DEPS=1): refuse a Bash command that names a package to add or
// upgrade. Decided from the command text alone: within each top-level segment (see segments()),
// a package is a word that is not a flag, path, URL, redirect or flag value.
const ADDS = /^((npm|pnpm|bun) (install|i|add)|(yarn|cargo|uv) add|go get|pip3? install)$/;
const EXEMPT = /^(-g|--global|--dry-run)$/;
// Flags whose next word is their value, not a package.
const TAKES_VALUE = new Set(['--prefix', '--filter', '--omit', '--include', '--registry', '--workspace', '-w', '--cwd', '--dir', '-C',
  '--index-url', '-i', '--extra-index-url', '--python', '--target', '-t', '--manifest-path', '--package', '-p', '--features', '-F',
  '--git', '--branch', '--tag', '--rev', '--path', '--rename', '--tag-version', '--cache', '--loglevel',
  '-r', '-e', '-c', '--requirement', '--editable', '--constraint', '-f', '--find-links', '--group', '--reporter', '--cpu', '--os',
  '--install-strategy', '--depth', '--otp', '--backend', '--root-user-action', '--timeout', '--progress-bar']);
// Where a short flag above is a switch instead.
const SWITCH = new Map(Object.entries({ pnpm: ['-w', '-r'], go: ['-t'], yarn: ['-C'], uv: ['--editable'], npm: ['-f', '-p'], bun: ['-f', '-p'] }));

// Whitespace-separated words with each quoted run kept whole and its quotes removed.
function words(text) {
  const out = [];
  let word = '';
  let quote = '';
  let esc = false;
  for (const c of text) {
    if (esc || (c === '\\' && quote !== "'")) { if (esc) word += c; esc = !esc; } else if (quote ? c === quote : c === '"' || c === "'") quote = quote ? '' : c;
    else if (!quote && /\s/.test(c)) { if (word) out.push(word); word = ''; } else word += c;
  }
  if (word) out.push(word);
  return out;
}

function addedPackages(text) {
  const command = text.replace(/\\\n/g, ' ');
  const pkgs = [];
  for (const [start, end] of segments(command) || []) {
    const w = words(command.slice(start, end).split('|')[0]);
    while (/^\w+=/.test(w[0])) w.shift();
    const rest = w.slice(2);
    if (!ADDS.test(`${w[0]} ${w[1]}`) || rest.some(a => EXEMPT.test(a))) continue;
    let skip = false;
    for (const a of rest) {
      if (skip) { skip = false; continue; }
      if (/^(\d*|&)[<>]/.test(a)) { skip = /[<>]$/.test(a); continue; }
      if (TAKES_VALUE.has(a) && !(SWITCH.get(w[0]) || []).includes(a)) { skip = true; continue; }
      const base = a.replace(/(?!^)[@=<>~^![].*/, '');
      if (base.replace(/^@/, '').split('/').every(p => /^\w[\w.-]*$/.test(p))) pkgs.push(base);
    }
  }
  return pkgs;
}

function guardDenial(command, env) {
  const allowed = (env.PURITANICAL_GUARD_DEPS_ALLOW || '').toLowerCase().split(/[\s,]+/);
  const pkgs = addedPackages(command).filter(p => !allowed.includes(p.toLowerCase()));
  if (!pkgs.length) return null;
  return `Puritanical guard: this command adds ${pkgs.join(', ')}. Rule: never add a dependency for a few lines; use the standard library or code already installed. ` +
    `If it is needed, ask the user. They can allow it with PURITANICAL_GUARD_DEPS_ALLOW=${pkgs.join(',')} or turn the guard off with PURITANICAL_GUARD_DEPS=0.`;
}

function hook(input) {
  const payload = JSON.parse(input.replace(/^\uFEFF/, ''));
  // Loaded before the env checks: it maps old CHISLE_* settings onto PURITANICAL_* (formerly Chisle).
  const { getClaudeDir, readFlag } = require('./puritanical-config');
  const env = process.env;
  const command = (payload.tool_input || {}).command;
  const isShellTool = payload.tool_name === 'Bash' || payload.tool_name === 'PowerShell';
  const denial = env.PURITANICAL_GUARD_DEPS === '1' && isShellTool && typeof command === 'string'
    ? guardDenial(command, env) : null;
  if (denial) {
    process.stdout.write(JSON.stringify({ hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'deny', permissionDecisionReason: denial } }));
    return;
  }
  if (process.platform === 'win32') return;
  if (env.PURITANICAL_COMPRESS === '0' || env.PURITANICAL_COMPRESS_FILTERS === '0' ||
      env.PURITANICAL_COMPRESS_WRAP === '0' || payload.tool_name !== 'Bash') return;
  if (payload.permission_mode !== 'bypassPermissions' && env.PURITANICAL_COMPRESS_WRAP !== '1') return;
  const mode = readFlag(path.join(getClaudeDir(), '.puritanical-active'));
  if (!mode || mode === 'off') return;
  const toolInput = payload.tool_input || {};
  const prefix = `${quote(process.execPath)} ${quote(__filename)} -- `;
  const next = rewriteCommand(toolInput.command, prefix, guardedPrograms(payload.cwd, getClaudeDir()));
  if (!next) return;
  process.stdout.write(JSON.stringify({
    hookSpecificOutput: { hookEventName: 'PreToolUse', updatedInput: { ...toolInput, command: next } },
  }));
}

// Words of Antigravity's deny and ask command rules: `command(prefix)` or
// `unsandboxed(prefix)` (https://antigravity.google/docs/permissions). Every
// word counts, so `command(FOO=1 npm install)` still guards npm. A wildcard or
// regex rule could name any program, and so could a rule or list it cannot
// read, so each of those guards them all. Rules for the other documented
// actions guard nothing; any other rule, `Command(npm)` included, guards all.
function antigravityGuarded(perms) {
  if (perms === undefined) return new Set();
  if (!perms || typeof perms !== 'object' || Array.isArray(perms)) return new Set(['*']);
  const out = new Set();
  for (const list of [perms.deny, perms.ask]) {
    for (const rule of list === undefined ? [] : [].concat(Array.isArray(list) ? list : null)) {
      const m = typeof rule === 'string' && rule.match(/^(command|unsandboxed|read_file|write_file|read_url|execute_url|download_url|mcp)\((.*)\)$/);
      if (!m) { out.add('*'); continue; }
      if (m[1] !== 'command' && m[1] !== 'unsandboxed') continue;
      const target = m[2];
      const words = guardWords(target);
      for (const word of !words.length || target.includes('*') || target.trim().startsWith('regex:') ? ['*'] : words) out.add(word);
    }
  }
  return out;
}

// Antigravity CLI's settings ({} when it has none), or null unless the
// payload's transcript is where the documentation puts a CLI session's,
// ~/.gemini/antigravity-cli/brain/<conversationId>/.system_generated/logs/transcript.jsonl
// (its examples write it with a leading ~), or when the settings file cannot
// be read as a JSON object. POSIX paths: the hook does nothing on Windows.
function cliSettings(payload) {
  const cli = path.join(os.homedir(), '.gemini', 'antigravity-cli');
  const transcript = typeof payload.transcriptPath === 'string' ? payload.transcriptPath.replace(/^~(?=\/)/, () => os.homedir()) : '';
  const m = transcript.startsWith(cli + '/') && transcript.slice(cli.length).match(/^\/brain\/([\w-]+)\/\.system_generated\/logs\/transcript\.jsonl$/);
  if (!m || m[1] !== payload.conversationId) return null;
  let settings;
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- Read-only parse of the settings file Antigravity CLI itself reads.
  try { settings = JSON.parse(fs.readFileSync(path.join(cli, 'settings.json'), 'utf8')); } catch (e) { settings = e.code === 'ENOENT' ? {} : null; } // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  return settings && typeof settings === 'object' && !Array.isArray(settings) ? settings : null;
}

// The rewritten CommandLine, or null to leave the call as it is. The payload is
// { toolCall: { name: 'run_command', args: { CommandLine, IsDaemon } }, transcriptPath }
// (https://antigravity.google/docs/hooks). Only an Antigravity CLI session is
// rewritten, known by its transcript under ~/.gemini/antigravity-cli: the App
// and the IDE keep their permission rules where this hook cannot read them.
// Opt-in only, by its own PURITANICAL_ANTIGRAVITY_WRAP=1, read before the
// config module copies CHISLE_* names across so no old name turns it on and
// Claude Code's PURITANICAL_COMPRESS_WRAP does not either. It reads the Global-scope
// rules in ~/.gemini/antigravity-cli/settings.json, but not the Project and
// Shared scopes or a remote agent's rules, which have no documented file, and
// a rule there might not match the rewritten command. It never wraps a program
// a deny or ask rule it can read names, nothing when the file is there but
// unreadable, and never a daemon, whose output the runner would hold until it exits.
function antigravityRewrite(payload) {
  const env = process.env;
  const optedIn = env.PURITANICAL_ANTIGRAVITY_WRAP === '1';
  const { getDefaultMode } = require('./puritanical-config');
  const call = (payload && payload.toolCall) || {};
  if (process.platform === 'win32' || !optedIn || call.name !== 'run_command' || !call.args || call.args.IsDaemon ||
      env.PURITANICAL_COMPRESS === '0' || env.PURITANICAL_COMPRESS_FILTERS === '0' || getDefaultMode() === 'off') return null;
  const settings = cliSettings(payload);
  if (!settings) return null;
  const prefix = `${quote(process.execPath)} ${quote(__filename)} --state-dir ${quote(path.join(os.homedir(), '.gemini', 'config'))} -- `;
  return rewriteCommand(call.args.CommandLine, prefix, antigravityGuarded(settings.permissions));
}

// Antigravity's answer: always JSON with a decision, as its hook contract
// requires. 'allow' hands the call on to the next hook and the default
// permission policy, so the hook approves nothing; `overwrite` replaces
// CommandLine. Any payload it does not recognise passes through unchanged.
function antigravityAnswer(input) {
  let next = null;
  try { next = antigravityRewrite(JSON.parse(input.replace(/^\uFEFF/, ''))); } catch {}
  return JSON.stringify(next ? { decision: 'allow', overwrite: { CommandLine: next } } : { decision: 'allow' });
}

const MAX_CAPTURE_BYTES = 4 * 1024 * 1024;
const WINDOW_BYTES = 64 * 1024;
const MAX_LINE_BYTES = 4096;
const MAX_SALVAGED = 12;
const DEFAULT_LIMITS = { maxChars: 8000, headLines: 60, tailLines: 40 };

function commas(n) {
  const s = String(n);
  let out = '';
  for (let i = 0; i < s.length; i++) {
    if (i > 0 && (s.length - i) % 3 === 0) out += ',';
    out += s.charAt(i);
  }
  return out;
}

function splitsSurrogate(s, idx) {
  if (idx <= 0 || idx >= s.length) return false;
  const hi = s.charCodeAt(idx - 1);
  const lo = s.charCodeAt(idx);
  return hi >= 0xD800 && hi <= 0xDBFF && lo >= 0xDC00 && lo <= 0xDFFF;
}

function safePrefix(s, max) {
  let end = Math.min(s.length, max);
  if (splitsSurrogate(s, end)) end -= 1;
  return s.slice(0, end);
}

function safeSuffix(s, max) {
  let start = Math.max(0, s.length - max);
  if (splitsSurrogate(s, start)) start += 1;
  return s.slice(start);
}

function defaultSalvage(line) {
  try { return require('./puritanical-core-wasm.cjs').salvageLine(line); } catch { return null; }
}

function pushTail(state, slice) {
  const start = Math.max(0, slice.length - state.windowBytes);
  const tail = slice.subarray(start);
  const keepOld = Math.max(0, state.windowBytes - tail.length);
  if (!state.tailBuf) state.tailBuf = Buffer.allocUnsafe(state.windowBytes);
  if (state.tailLen > keepOld) {
    state.tailBuf.copy(state.tailBuf, 0, state.tailLen - keepOld, state.tailLen);
    state.tailLen = keepOld;
  }
  tail.copy(state.tailBuf, state.tailLen);
  state.tailLen += tail.length;
}

function appendLineFragment(state, slice) {
  const take = Math.min(MAX_LINE_BYTES - state.lineBytes, slice.length);
  if (take <= 0) return;
  // Copy the bounded slice so large incoming Buffers can be garbage-collected.
  state.lineParts.push(Buffer.from(slice.subarray(0, take)));
  state.lineBytes += take;
}

function finishScannedLine(state) {
  if (state.lineIdx >= state.headLines && state.salvaged.length < MAX_SALVAGED) {
    const text = Buffer.concat(state.lineParts).toString('utf8');
    const kept = state.salvage(text);
    if (kept != null) state.salvaged.push({ lineIdx: state.lineIdx, text: kept });
  }
  state.lineParts = [];
  state.lineBytes = 0;
  state.lineIdx += 1;
}

function feedStream(state, slice) {
  state.totalBytes += slice.length;
  state.lastByte = slice[slice.length - 1];
  if (state.headBytes < state.windowBytes) {
    const take = Math.min(state.windowBytes - state.headBytes, slice.length);
    // Copy the bounded slice so the 4 MiB prefix ArrayBuffer is not pinned.
    state.headParts.push(Buffer.from(slice.subarray(0, take)));
    state.headBytes += take;
  }
  pushTail(state, slice);
  let pos = 0;
  while (pos < slice.length) {
    const nl = slice.indexOf(0x0A, pos);
    const needText = state.lineIdx >= state.headLines && state.salvaged.length < MAX_SALVAGED;
    if (nl < 0) {
      if (needText) appendLineFragment(state, slice.subarray(pos));
      break;
    }
    if (needText) appendLineFragment(state, slice.subarray(pos, nl));
    state.newlines += 1;
    finishScannedLine(state);
    pos = nl + 1;
  }
}

function extractHeadLines(headText, headBytes, totalBytes, limits) {
  const parts = headText.split('\n');
  if (headBytes < totalBytes && parts.length > 1) parts.pop();
  const kept = parts.slice(0, limits.headLines);
  if (kept.length === 1 && headBytes < totalBytes) {
    kept[0] = safePrefix(kept[0], Math.floor(limits.maxChars / 2));
  }
  return kept;
}

function extractTailLines(tailText, tailLen, totalBytes, lastByte, limits) {
  if (limits.tailLines <= 0) return [];
  let t = tailText;
  if (totalBytes > tailLen) {
    const nl = t.indexOf('\n');
    t = nl >= 0 ? t.slice(nl + 1) : safeSuffix(t, Math.floor(limits.maxChars / 2));
  }
  if (lastByte === 0x0A && t.endsWith('\n')) t = t.slice(0, -1);
  return t.split('\n').slice(-limits.tailLines);
}

function formatOverflow(state, limits) {
  const totalLines = state.newlines + (state.lastByte === 0x0A ? 0 : 1);
  const headBuf = Buffer.concat(state.headParts);
  const tailBuf = state.tailBuf.subarray(0, state.tailLen);
  const headText = headBuf.toString('utf8');
  const tailText = tailBuf.toString('utf8');
  const spillNote = state.spillPath
    ? ` First ${commas(state.spilledBytes)} bytes saved to ${state.spillPath} (grep it, do not re-run)`
    : '';
  if (totalLines <= limits.headLines + limits.tailLines) {
    const keep = Math.floor(limits.maxChars / 2);
    return `${safePrefix(headText, keep)}\n... [puritanical: streamed ${commas(state.totalBytes)} bytes, kept head and tail.${spillNote}] ...\n${safeSuffix(tailText, keep)}`;
  }
  const headParts = extractHeadLines(headText, headBuf.length, state.totalBytes, limits);
  const tailParts = extractTailLines(tailText, tailBuf.length, state.totalBytes, state.lastByte, limits);
  const tailStart = totalLines - tailParts.length;
  const keptSalvaged = state.salvaged.filter(s => s.lineIdx < tailStart).map(s => s.text);
  const salvageNote = keptSalvaged.length === 0
    ? ''
    : `, and ${keptSalvaged.length} error-like ${keptSalvaged.length === MAX_SALVAGED ? 'lines (limit)' : 'line(s) below'}`;
  const marker = `... [puritanical: streamed ${commas(state.totalBytes)} bytes (${commas(totalLines)} lines), kept first ${headParts.length}, last ${tailParts.length}${salvageNote}.${spillNote}] ...`;
  const body = [...headParts, marker, ...keptSalvaged, ...tailParts].join('\n');
  return state.lastByte === 0x0A ? `${body}\n` : body;
}

function createStreamCapture(opts = {}) {
  const maxBytes = opts.maxBytes ?? MAX_CAPTURE_BYTES;
  const windowBytes = opts.windowBytes ?? WINDOW_BYTES;
  const headLines = opts.headLines ?? DEFAULT_LIMITS.headLines;
  const onSpill = opts.onSpill || null;
  const salvage = opts.salvage || defaultSalvage;
  const state = {
    maxBytes, windowBytes, headLines, salvage, overflowed: false,
    chunks: [], totalBytes: 0, newlines: 0, lastByte: 0,
    headParts: [], headBytes: 0, tailBuf: null, tailLen: 0,
    lineParts: [], lineBytes: 0, lineIdx: 0, salvaged: [],
    spillPath: null, spilledBytes: 0,
  };
  return {
    push(chunk) {
      const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      if (buf.length === 0) return;
      if (!state.overflowed) {
        if (state.totalBytes + buf.length <= state.maxBytes) {
          state.chunks.push(buf);
          state.totalBytes += buf.length;
          return;
        }
        const need = state.maxBytes - state.totalBytes;
        const prefix = Buffer.concat([...state.chunks, buf.subarray(0, need)]);
        state.chunks = [];
        state.totalBytes = 0;
        state.overflowed = true;
        if (onSpill) {
          try { state.spillPath = onSpill(prefix); } catch {}
          if (state.spillPath) state.spilledBytes = prefix.length;
        }
        if (prefix.length > 0) feedStream(state, prefix);
        if (need < buf.length) feedStream(state, buf.subarray(need));
        return;
      }
      feedStream(state, buf);
    },
    finish(limits) {
      if (!state.overflowed) return { overflowed: false, buffer: Buffer.concat(state.chunks) };
      const text = formatOverflow(state, limits);
      return { overflowed: true, text, totalBytes: state.totalBytes, spillPath: state.spillPath };
    },
  };
}

function filterCapture(capture, limits, dir, command, transform) {
  const result = capture.finish(limits);
  if (result.overflowed) {
    return { out: result.text, saved: Math.max(0, result.totalBytes - result.text.length) };
  }
  if (!transform) return { out: result.buffer, saved: 0 };
  try {
    const text = result.buffer.toString('utf8');
    const t = text && transform(text, limits, 'Bash', dir, command);
    if (t == null) return { out: result.buffer, saved: 0 };
    const body = t.endsWith('\n') || !text.endsWith('\n') ? t : `${t}\n`;
    return { out: body, saved: Math.max(0, text.length - t.length) };
  } catch { return { out: result.buffer, saved: 0 }; }
}

function loadRunContext(stateDir, load = require) {
  try {
    const { transform, limitsFor, recordSavings, spill } = load('./puritanical-compress-output');
    const { getClaudeDir } = load('./puritanical-config');
    const limits = limitsFor();
    const dir = stateDir || getClaudeDir();
    return { transform, recordSavings, limits, dir, onSpill: (prefix) => spill(prefix.toString('utf8'), 'Bash', dir) };
  } catch {
    return { transform: null, recordSavings: null, limits: DEFAULT_LIMITS, dir: stateDir, onSpill: null };
  }
}

// stateDir: where spill files and savings go (Claude Code's folder unless given).
function run(argv, stateDir) {
  const command = argv.map(quote).join(' ');
  // The user's own Bash command, already approved by Claude Code, run without a shell.
  const child = spawn(argv[0], argv.slice(1), { stdio: ['inherit', 'pipe', 'pipe'] }); // nosemgrep: javascript.lang.security.detect-child-process.detect-child-process
  // With `2>&1` (or Claude Code capturing both into one file) stdout and
  // stderr share a destination: keep them in one buffer, in arrival order,
  // so an error line stays where it happened instead of trailing the output.
  let merged = false;
  try { const a = fs.fstatSync(1), b = fs.fstatSync(2); merged = a.dev === b.dev && a.ino === b.ino; } catch {}
  const ctx = loadRunContext(stateDir);
  const outCap = createStreamCapture({ headLines: ctx.limits.headLines, onSpill: ctx.onSpill });
  const errCap = merged ? outCap : createStreamCapture({ headLines: ctx.limits.headLines, onSpill: ctx.onSpill });
  let failed = false;
  child.stdout.on('data', d => outCap.push(d));
  child.stderr.on('data', d => errCap.push(d));
  for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(sig, () => { try { child.kill(sig); } catch {} });
  child.on('error', (e) => {
    failed = true;
    process.stderr.write(`${argv[0]}: ${e.code === 'ENOENT' ? 'command not found' : e.message}\n`);
    process.exitCode = e.code === 'ENOENT' ? 127 : 126;
  });
  child.on('close', (code, signal) => {
    if (failed) return;
    const o = filterCapture(outCap, ctx.limits, ctx.dir, command, ctx.transform);
    const e = merged ? { out: Buffer.alloc(0), saved: 0 } : filterCapture(errCap, ctx.limits, ctx.dir, command, ctx.transform);
    const res = [o.out, e.out];
    if (ctx.recordSavings && o.saved + e.saved > 0) {
      try { ctx.recordSavings(o.saved + e.saved, ctx.dir); } catch {}
    }
    process.stdout.write(res[0]);
    process.stderr.write(res[1]);
    process.exitCode = code != null ? code : 128 + (SIGNALS.get(signal) || 0);
  });
}

if (require.main === module) {
  const argv = process.argv;
  const dash = argv.indexOf('--');
  if (dash > 1 && argv.length > dash + 1) run(argv.slice(dash + 1), argv[2] === '--state-dir' ? argv[3] : null);
  else {
    let input = '';
    process.stdin.on('data', c => { input += c; });
    process.stdin.on('end', () => {
      if (argv[2] === '--antigravity') process.stdout.write(antigravityAnswer(input));
      else { try { hook(input); } catch {} }
    });
  }
}

module.exports = {
  segments, rewriteCommand, guardedPrograms, antigravityGuarded, addedPackages,
  collectClaudeBashRules, createStreamCapture, filterCapture, loadRunContext, MAX_CAPTURE_BYTES, WINDOW_BYTES,
};
