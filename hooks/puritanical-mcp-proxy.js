#!/usr/bin/env node
/* global module, process, require -- Node.js runtime */
// puritanical — stdio MCP proxy: tool-output compression for any MCP host.
//
// Most agents cannot rewrite a tool result from a hook (Windsurf, Cline,
// Kiro, Gemini, Qwen; Cursor only for MCP), but every one of them launches
// stdio MCP servers from a command line it does not inspect. Wrapping that
// command puts Puritanical between host and server:
//
//   node puritanical-mcp-proxy.js -- <original command> [args...]
//
// Bytes pass through untouched in both directions, except the JSON-RPC
// response to a `tools/call` request: its `content[]` text blocks go through
// the same scrub + elide core as every other harness (head/tail kept, error
// lines salvaged, full original spilled to disk). Everything else — init,
// tools/list, notifications, resources, malformed lines — is forwarded
// byte-identical. `npx @yungsnat/puritanical@latest mcp wrap` rewrites host configs to use it.
//
// Deliberately absent:
//   - dedup markers: one server process can outlive a chat and serve the
//     next one, whose context never saw the earlier copy.
//   - read/edit-shaped tools (read_file, get_file_contents, edit_file, ...):
//     their output feeds exact-match edits. Skipped by name.
//   - structuredContent: left as-is; hosts that forward it get it unchanged.
//
// Never breaks the server: any compressor error forwards the original line.
// Tunables: PURITANICAL_COMPRESS=0, PURITANICAL_DEFAULT_MODE=off, PURITANICAL_COMPRESS_MAX_CHARS
// (+ HEAD/TAIL_LINES), PURITANICAL_COMPRESS_SPILL=0, PURITANICAL_STATE_DIR (spill + stats,
// default ~/.config/puritanical).

'use strict';

const cp = require('child_process');
const { StringDecoder } = require('string_decoder');
const core = require('./puritanical-compress-output');
const { getDefaultMode, getConfigDir, quoteWin, launchPlan, findOnPath } = require('./puritanical-config');

const IS_WIN = process.platform === 'win32';

const MAX_PENDING_LINE = 16 * 1024 * 1024; // drop observation of absurd lines

function mcpToolAllowed(name) {
  // Tool names whose output may feed a later exact-match edit, or is file
  // content the model quotes back: the hook's shared guard, on the raw name.
  return typeof name === 'string' && !!name && !core.unsafeToolName(name);
}

function stateDir() {
  return process.env.PURITANICAL_STATE_DIR || getConfigDir();
}

// Compress one tools/call result by locating each content[].text JSON string
// span in the raw line so structuredContent, _meta, ids, numbers above 2^53,
// formatting and duplicate keys outside the rewritten text stay byte-identical.
function skipWs(s, i) {
  while (i < s.length && (s.charCodeAt(i) === 32 || s.charCodeAt(i) === 9 || s.charCodeAt(i) === 13 || s.charCodeAt(i) === 10)) i += 1;
  return i;
}

function skipJsonString(s, i) {
  i += 1;
  while (i < s.length && s.charCodeAt(i) !== 34) {
    i += s.charCodeAt(i) === 92 ? 2 : 1;
  }
  return i + 1;
}

function skipJsonValue(s, i) {
  const first = s.charCodeAt(i);
  if (first === 34) return skipJsonString(s, i);
  if (first !== 123 && first !== 91) {
    while (i < s.length && !',}] \t\r\n'.includes(s.charAt(i))) i += 1;
    return i;
  }
  let depth = 0;
  do {
    const c = s.charCodeAt(i);
    if (c === 34) { i = skipJsonString(s, i); continue; }
    if (c === 123 || c === 91) depth += 1;
    else if (c === 125 || c === 93) depth -= 1;
    i += 1;
  } while (depth > 0 && i < s.length);
  return i;
}

function jsonIdKey(line, start, end) {
  const raw = line.slice(start, end);
  const first = line.charCodeAt(start);
  if (first === 34) return JSON.stringify(JSON.parse(raw));
  if (first === 45 || (first >= 48 && first <= 57)) {
    const n = Number(raw);
    return !raw.includes('.') && !raw.includes('e') && !raw.includes('E') && Number.isSafeInteger(n) ? String(n) : 'num:' + raw;
  }
  return null;
}

function walkJsonObject(s, start, onEntry) {
  let i = skipWs(s, start + 1);
  while (i < s.length && s.charCodeAt(i) !== 125) {
    const keyEnd = skipJsonString(s, i);
    const key = JSON.parse(s.slice(i, keyEnd));
    const valStart = skipWs(s, skipWs(s, keyEnd) + 1);
    const valEnd = skipJsonValue(s, valStart);
    onEntry(key, valStart, valEnd);
    i = skipWs(s, valEnd);
    if (s.charCodeAt(i) === 44) i = skipWs(s, i + 1);
  }
}

function walkJsonArray(s, start, onElem) {
  let i = skipWs(s, start + 1);
  while (i < s.length && s.charCodeAt(i) !== 93) {
    const valEnd = skipJsonValue(s, i);
    onElem(i, valEnd);
    i = skipWs(s, valEnd);
    if (s.charCodeAt(i) === 44) i = skipWs(s, i + 1);
  }
}

function collectBlockEdit(line, blockStart, tool, limits, edits) {
  let isText = false;
  let textSpan = null;
  let textCount = 0;
  walkJsonObject(line, blockStart, (key, vs, ve) => {
    if (key === 'type') isText = line.charCodeAt(vs) === 34 && JSON.parse(line.slice(vs, ve)) === 'text';
    else if (key === 'text') { textSpan = line.charCodeAt(vs) === 34 ? [vs, ve] : null; textCount += 1; }
  });
  if (!isText || !textSpan || textCount !== 1) return 0;
  const orig = JSON.parse(line.slice(textSpan[0], textSpan[1]));
  if (orig.includes('[puritanical:')) return 0; // already compressed upstream
  const updated = core.transform(orig, limits, 'mcp-' + tool, stateDir());
  if (updated == null || updated.length >= orig.length) return 0;
  edits.push([textSpan[0], textSpan[1], JSON.stringify(updated)]);
  return orig.length - updated.length;
}

function collectResultEdits(line, resultStart, tool, limits, edits) {
  let contentStart = -1;
  walkJsonObject(line, resultStart, (key, vs) => {
    if (key === 'content') contentStart = vs;
  });
  if (contentStart === -1 || line.charCodeAt(contentStart) !== 91) return 0;
  let saved = 0;
  walkJsonArray(line, contentStart, (elemStart) => {
    if (line.charCodeAt(elemStart) === 123) {
      saved += collectBlockEdit(line, elemStart, tool, limits, edits);
    }
  });
  return saved;
}

function collectMessageEdits(line, objStart, pending, limits, edits) {
  let idSpan = null;
  let resultStart = -1;
  walkJsonObject(line, objStart, (key, vs, ve) => {
    if (key === 'id') idSpan = [vs, ve];
    else if (key === 'result') resultStart = vs;
  });
  if (!idSpan || resultStart === -1) return 0;
  const key = jsonIdKey(line, idSpan[0], idSpan[1]);
  if (key === null) return 0;
  const tool = pending.get(key);
  if (tool === undefined) return 0;
  pending.delete(key);
  if (!mcpToolAllowed(tool) || line.charCodeAt(resultStart) !== 123) return 0;
  return collectResultEdits(line, resultStart, tool, limits, edits);
}

function spliceEdits(line, edits) {
  let out = '';
  let pos = 0;
  for (const [start, end, replacement] of edits) {
    out += line.slice(pos, start) + replacement;
    pos = end;
  }
  return out + line.slice(pos);
}

// One server→host line. Returns the line to forward (original when untouched).
function rewriteLine(line, pending) {
  if (!pending.size || line.indexOf('"result"') === -1) return line;
  try { JSON.parse(line); } catch { return line; }
  const root = skipWs(line, 0);
  const ch = line.charCodeAt(root);
  if (ch !== 123 && ch !== 91) return line;
  const limits = core.limitsFor();
  const edits = [];
  let saved = 0;
  if (ch === 123) {
    saved = collectMessageEdits(line, root, pending, limits, edits);
  } else {
    walkJsonArray(line, root, (elemStart) => {
      if (line.charCodeAt(elemStart) === 123) {
        saved += collectMessageEdits(line, elemStart, pending, limits, edits);
      }
    });
  }
  if (!saved) return line;
  core.recordSavings(saved, stateDir());
  return spliceEdits(line, edits);
}

function observeMessage(line, objStart, pending) {
  let method = null;
  let idSpan = null;
  let paramsStart = -1;
  walkJsonObject(line, objStart, (key, vs, ve) => {
    if (key === 'method') method = line.charCodeAt(vs) === 34 ? JSON.parse(line.slice(vs, ve)) : null;
    else if (key === 'id') idSpan = [vs, ve];
    else if (key === 'params') paramsStart = vs;
  });
  if (method === 'tools/call' && idSpan) {
    const key = jsonIdKey(line, idSpan[0], idSpan[1]);
    if (key === null) return;
    let tool = '';
    if (paramsStart !== -1 && line.charCodeAt(paramsStart) === 123) {
      walkJsonObject(line, paramsStart, (k, vs, ve) => {
        if (k === 'name') tool = line.charCodeAt(vs) === 34 ? JSON.parse(line.slice(vs, ve)) : '';
      });
    }
    pending.set(key, tool);
  } else if (method === 'notifications/cancelled' && paramsStart !== -1 && line.charCodeAt(paramsStart) === 123) {
    let reqIdSpan = null;
    walkJsonObject(line, paramsStart, (k, vs, ve) => {
      if (k === 'requestId') reqIdSpan = [vs, ve];
    });
    if (reqIdSpan) {
      const key = jsonIdKey(line, reqIdSpan[0], reqIdSpan[1]);
      if (key !== null) pending.delete(key);
    }
  }
}

// One host→server line: remember which request ids are tool calls.
function observeRequest(line, pending) {
  if (line.indexOf('tools/call') === -1 && line.indexOf('notifications/cancelled') === -1) return;
  try { JSON.parse(line); } catch { return; }
  const root = skipWs(line, 0);
  const ch = line.charCodeAt(root);
  if (ch === 123) observeMessage(line, root, pending);
  else if (ch === 91) {
    walkJsonArray(line, root, (s) => {
      if (line.charCodeAt(s) === 123) observeMessage(line, s, pending);
    });
  }
}

function flushSplitLine(st, chunk, start, end) {
  if (st.dropping) {
    if (st.onOverflow) st.onOverflow(chunk.slice(start, end + 1));
    st.dropping = false;
    return;
  }
  const seg = chunk.slice(start, end);
  const raw = st.parts.length ? st.parts.join('') + seg : seg;
  st.parts = [];
  st.len = 0;
  if (st.maxLine && raw.length > st.maxLine) {
    if (st.onOverflow) st.onOverflow(raw + '\n');
    return;
  }
  const cr = raw.endsWith('\r');
  st.onLine(cr ? raw.slice(0, -1) : raw, cr ? '\r\n' : '\n');
}

function bufferSplitTail(st, tail) {
  if (st.dropping) {
    if (st.onOverflow) st.onOverflow(tail);
    return;
  }
  st.parts.push(tail);
  st.len += tail.length;
  if (st.maxLine && st.len > st.maxLine) {
    const flushed = st.parts.join('');
    st.parts = [];
    st.len = 0;
    st.dropping = true;
    if (st.onOverflow) st.onOverflow(flushed);
  }
}

// Splits a byte stream into lines, calling onLine(lineWithoutNewline, eol).
// When maxLine is set, any line exceeding it flushes untouched via onOverflow
// (if supplied) and skips observation until the next newline.
function lineSplitter(onLine, maxLine, onOverflow) {
  const st = { parts: [], len: 0, dropping: false, onLine, maxLine, onOverflow };
  return {
    push(chunk) {
      let start = 0;
      let i;
      while ((i = chunk.indexOf('\n', start)) !== -1) {
        flushSplitLine(st, chunk, start, i);
        start = i + 1;
      }
      if (start < chunk.length) bufferSplitTail(st, chunk.slice(start));
    },
    rest() {
      const r = st.parts.length ? st.parts.join('') : '';
      st.parts = [];
      st.len = 0;
      st.dropping = false;
      return r;
    },
    get size() { return st.len; },
  };
}

// Stream error handlers. Writes to a server that has exited fail with EPIPE;
// the child's close handler reports its exit status, so that error is dropped.
function ignoreServerGone() {
  return function serverGone() {};
}

// The host stopped reading: stop the server and exit quietly.
function exitWhenHostGone(child) {
  return function hostGone() {
    try { child.kill(); } catch {}
    process.exit(0);
  };
}

function attachStreams(child, enabled, pending) {
  // Host → server: forward raw, observe tool calls on the side.
  const reqLines = lineSplitter(line => observeRequest(line, pending), MAX_PENDING_LINE);
  const decoder = new StringDecoder('utf8');
  process.stdin.on('data', (chunk) => {
    child.stdin.write(chunk);
    if (!enabled) return;
    reqLines.push(decoder.write(chunk));
  });
  process.stdin.on('end', () => child.stdin.end());

  // Server → host: rewrite only tool-call responses. Paused while the host is
  // slow to read so a chatty server cannot balloon this process.
  if (!enabled) {
    child.stdout.pipe(process.stdout);
    return;
  }
  let draining = false;
  const writeHost = (text) => {
    if (!process.stdout.write(text) && !draining) {
      draining = true;
      child.stdout.pause();
      process.stdout.once('drain', () => {
        draining = false;
        child.stdout.resume();
      });
    }
  };
  const resLines = lineSplitter((line, eol) => {
    let out = line;
    try { out = rewriteLine(line, pending); } catch { out = line; }
    writeHost(out + eol);
  }, MAX_PENDING_LINE, writeHost);
  child.stdout.setEncoding('utf8');
  child.stdout.on('data', chunk => resLines.push(chunk));
  child.stdout.on('end', () => { const r = resLines.rest(); if (r) process.stdout.write(r); });
}

function main(argv) {
  const sep = argv.indexOf('--');
  const cmd = sep === -1 ? argv : argv.slice(sep + 1);
  if (!cmd.length) {
    process.stderr.write('usage: puritanical-mcp-proxy -- <command> [args...]\n');
    process.exit(2);
  }

  // Windows MCP commands are usually npx/uvx shims (.cmd), which Node refuses
  // to spawn without a shell. Anything else, an .exe included, is spawned
  // directly, so no shell expands %VAR% or splits at a quote in its arguments.
  // The command comes from the user's own agent configuration and is trusted;
  // launchPlan escapes each argument of a shim line.
  const plan = launchPlan(cmd, IS_WIN, findOnPath);
  if (plan.error) {
    process.stderr.write('puritanical-mcp-proxy: cannot start ' + cmd[0] + ': ' + plan.error + '\n');
    process.exit(127);
  }
  // eslint-disable-next-line security-node/detect-child-process -- The command comes from the user's MCP config; a shell is used only for a .cmd shim, with escaped arguments.
  const child = cp.spawn(plan.file, plan.args, { stdio: ['pipe', 'pipe', 'inherit'], shell: plan.shell, windowsHide: true }); // nosemgrep: javascript_exec_rule-child-process, javascript.lang.security.audit.spawn-shell-true.spawn-shell-true, javascript.lang.security.detect-child-process.detect-child-process

  const enabled = process.env.PURITANICAL_COMPRESS !== '0' && getDefaultMode() !== 'off';
  const pending = new Map();

  child.on('error', (e) => {
    process.stderr.write('puritanical-mcp-proxy: cannot start ' + cmd[0] + ': ' + e.message + '\n');
    process.exit(127);
  });
  child.stdin.on('error', ignoreServerGone());
  process.stdout.on('error', exitWhenHostGone(child));

  attachStreams(child, enabled, pending);

  for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    process.on(sig, () => { try { child.kill(sig); } catch {} });
  }

  child.on('close', (code, signal) => {
    const status = code != null ? code : (signal ? 128 + (new Map(Object.entries(require('os').constants.signals)).get(signal) || 1) : 1);
    process.stdout.write('', () => process.exit(status));
  });
}

if (require.main === module) main(process.argv.slice(2));

module.exports = { mcpToolAllowed, rewriteLine, observeRequest, lineSplitter, exitWhenHostGone, quoteWin, MAX_PENDING_LINE };
