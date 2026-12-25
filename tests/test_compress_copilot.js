#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Tool-output compressor — GitHub Copilot CLI payload-shape tests.
// Run: node --test tests/test_compress_copilot.js
//
// Kept as a separate file from test_compress.js on purpose: it only touches
// the new Copilot-specific surface (isCopilotPayload, copilotToolAllowed,
// SAFE_TOOLS_COPILOT, and the Copilot branches inside processPayload/main),
// so it can be reviewed and, if needed, reverted independently of the
// existing Claude/Pi test suite.

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('child_process');

const {
  isCopilotPayload, copilotToolAllowed, processPayload, SAFE_TOOLS_COPILOT,
} = require('../hooks/puritanical-compress-output');
const {
  bigOutput, repoPath, restoreEnvironment, saveEnvironment, tempRoot,
} = require('./helpers/sandbox');

const COMPRESS_SCRIPT = repoPath('hooks', 'puritanical-compress-output.js');

function withCopilotHome(t, prefix) {
  const saved = saveEnvironment(['COPILOT_HOME']);
  t.after(() => restoreEnvironment(saved));
  process.env.COPILOT_HOME = tempRoot(t, prefix);
}

function runCopilotHook(t, prefix, payload) {
  const dir = tempRoot(t, prefix);
  return spawnSync(process.execPath, [COMPRESS_SCRIPT], {
    input: JSON.stringify(payload),
    encoding: 'utf8',
    env: Object.assign({}, process.env, { COPILOT_HOME: dir }),
  });
}

function copilotPayload(overrides) {
  return Object.assign({
    sessionId: 'copilot-sess-1',
    timestamp: 1700000000000,
    cwd: 'C:\\test',
    toolName: 'bash',
    toolArgs: {},
    toolResult: { resultType: 'success', textResultForLlm: bigOutput(500) },
  }, overrides);
}

// ── shape detection ──────────────────────────────────────────────────────────

test('isCopilotPayload recognizes the flat camelCase shape, not Claude/Pi shape', () => {
  assert.equal(isCopilotPayload(copilotPayload()), true);
  assert.equal(isCopilotPayload({ tool_name: 'Bash', tool_response: 'x' }), false);
  assert.equal(isCopilotPayload(null), false);
  assert.equal(isCopilotPayload({ toolName: 'bash' }), false); // toolResult missing
});

// ── copilotToolAllowed — mirrors toolAllowed's allow/deny split for Copilot ──

test('Copilot: view/create/edit (Read/Edit/Write equivalents) are NEVER compressed', () => {
  assert.equal(copilotToolAllowed('view'), false);
  assert.equal(copilotToolAllowed('create'), false);
  assert.equal(copilotToolAllowed('edit'), false);
});

test('Copilot: bash/powershell/grep/glob/web_fetch/web_search/task are compressible', () => {
  for (const t of SAFE_TOOLS_COPILOT) assert.equal(copilotToolAllowed(t), true);
});

test('Copilot: PURITANICAL_COMPRESS_TOOLS overrides the Copilot allowlist too', () => {
  process.env.PURITANICAL_COMPRESS_TOOLS = 'bash';
  assert.equal(copilotToolAllowed('grep'), false);
  assert.equal(copilotToolAllowed('bash'), true);
  delete process.env.PURITANICAL_COMPRESS_TOOLS;
});

// ── processPayload — Copilot branch of the full pipeline ────────────────────

test('processPayload compresses a big Copilot bash output', (t) => {
  withCopilotHome(t, 'puritanical-copilot-');
  const out = processPayload(copilotPayload(), 'on');
  assert.ok(out && out.includes('[puritanical: elided'));
});

test('processPayload passes small Copilot outputs through (null)', () => {
  const out = processPayload(copilotPayload({ toolResult: { resultType: 'success', textResultForLlm: 'tiny' } }), 'on');
  assert.equal(out, null);
});

test('processPayload never touches view/create/edit for Copilot', () => {
  const out = processPayload(copilotPayload({ toolName: 'view' }), 'on');
  assert.equal(out, null);
});

test('Copilot dedup: identical consecutive output becomes a marker, isolated per state dir', (t) => {
  withCopilotHome(t, 'puritanical-copilot-dedup-');
  const payload = copilotPayload({
    toolResult: { resultType: 'success', textResultForLlm: 'FAIL test_x\n' + 'ctx '.repeat(1000) },
  });
  const first = processPayload(payload, 'on');
  assert.equal(processPayload({ ...payload, agentId: 'other' }, 'on'), null);
  const second = processPayload(payload, 'on');
  assert.ok(second && second.includes('byte-identical to the previous bash result'));
  assert.notDeepEqual(first, second);

  // New session must not dedup against the old one.
  const newSession = processPayload({ ...payload, sessionId: 'copilot-sess-2' }, 'on');
  assert.ok(newSession == null || !newSession.includes('byte-identical'));
});

test('Copilot dedup is skipped silently when sessionId is absent', (t) => {
  withCopilotHome(t, 'puritanical-copilot-nosess-');
  const payload = copilotPayload({ sessionId: undefined, toolResult: { resultType: 'success', textResultForLlm: 'z '.repeat(2000) } });
  delete payload.sessionId;
  const first = processPayload(payload, 'on');
  const second = processPayload(payload, 'on');
  assert.ok(first == null || !first.includes('byte-identical'));
  assert.ok(second == null || !second.includes('byte-identical'));
});

test('PURITANICAL_COMPRESS=0 kill switch also applies to the Copilot branch', () => {
  process.env.PURITANICAL_COMPRESS = '0';
  assert.equal(processPayload(copilotPayload(), 'on'), null);
  delete process.env.PURITANICAL_COMPRESS;
});

// ── main() end-to-end: Copilot's own modifiedResult output shape ────────────
// The only way to exercise main()'s mode-selection (always 'on' for a
// Copilot-shaped payload, no flag-file read) and its
// { modifiedResult: { textResultForLlm } } output builder is to run the
// script as Copilot CLI itself would: JSON on stdin, JSON on stdout.

test('main(): Copilot payload on stdin produces modifiedResult on stdout', (t) => {
  const r = runCopilotHook(t, 'puritanical-copilot-main-', copilotPayload());
  assert.equal(r.status, 0);
  const out = JSON.parse(r.stdout);
  assert.equal(out.modifiedResult.resultType, 'success');
  assert.ok(out.modifiedResult.textResultForLlm.includes('[puritanical: elided'));
  assert.equal(out.hookSpecificOutput, undefined); // never the Claude/Pi shape
});

test('main(): small Copilot output produces no stdout at all', (t) => {
  const r = runCopilotHook(
    t,
    'puritanical-copilot-main-noop-',
    copilotPayload({ toolResult: { resultType: 'success', textResultForLlm: 'tiny' } }),
  );
  assert.equal(r.status, 0);
  assert.equal(r.stdout, '');
});

test('main(): a failed tool call keeps its resultType through compression', (t) => {
  const r = runCopilotHook(
    t,
    'puritanical-copilot-main-err-',
    copilotPayload({ toolResult: { resultType: 'error', textResultForLlm: bigOutput(500) } }),
  );
  assert.equal(r.status, 0);
  const out = JSON.parse(r.stdout);
  assert.equal(out.modifiedResult.resultType, 'error'); // not relabeled 'success'
  assert.ok(out.modifiedResult.textResultForLlm.includes('[puritanical: elided'));
});

// Same invariant as the Claude path: the allowlist override must not be able to
// re-enable Copilot's Read/Edit/Write equivalents. Their output feeds
// exact-match edits.
test('Copilot: PURITANICAL_COMPRESS_TOOLS cannot re-enable view/create/edit', () => {
  const saved = process.env.PURITANICAL_COMPRESS_TOOLS;
  process.env.PURITANICAL_COMPRESS_TOOLS = 'bash,view,create,edit,str_replace';
  try {
    for (const t of ['view', 'create', 'edit', 'str_replace']) {
      assert.equal(copilotToolAllowed(t), false, `${t} must stay excluded`);
    }
    assert.equal(copilotToolAllowed('bash'), true, 'the override itself must still work');
  } finally {
    if (saved !== undefined) process.env.PURITANICAL_COMPRESS_TOOLS = saved;
    else delete process.env.PURITANICAL_COMPRESS_TOOLS;
  }
});

test('Copilot: processPayload never compresses a view payload, override or not', () => {
  const saved = process.env.PURITANICAL_COMPRESS_TOOLS;
  process.env.PURITANICAL_COMPRESS_TOOLS = 'view';
  try {
    assert.equal(processPayload(copilotPayload({ toolName: 'view' }), 'on'), null);
  } finally {
    if (saved !== undefined) process.env.PURITANICAL_COMPRESS_TOOLS = saved;
    else delete process.env.PURITANICAL_COMPRESS_TOOLS;
  }
});
