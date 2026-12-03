#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Regression tests for installer defects: fenced-block removal spacing, Gemini
// extension matching, non-command hooks, install ordering, MCP server launch
// quoting and --update over edited project rules.
// Run: node --test tests/test_installer_defects.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const isolateWorkingDirectory = require('./fixtures/working-directory');
const {
  exists, makeDir, readText, repoPath, under, writeText,
} = require('./helpers/sandbox');

const FENCE = require('../bin/lib/fence');
const ENV = require('../bin/lib/env');
const S = require('../bin/lib/settings');
const CONFIG = require('../hooks/puritanical-config');

const CLI = repoPath('bin', 'install.js');

isolateWorkingDirectory();

function runCLI(args, env) {
  const r = spawnSync(process.execPath, [CLI, ...args, '--no-color'], {
    encoding: 'utf8', timeout: 15000, input: '', env: { ...process.env, CI: '1', ...env },
  });
  return { status: r.status === null ? 1 : r.status, out: String(r.stdout || '') + String(r.stderr || '') };
}

// ── 1. fenced-block removal leaves the rest of the file alone ────────────────

const FAR_GAP = 'top\n\n\n\nbottom (4 newlines above stay)\n';

test('withoutFence changes only the spacing where the block was', () => {
  const txt = `${FAR_GAP}\n${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\n\n\ntail\n`;
  assert.equal(FENCE.withoutFence(txt), `${FAR_GAP}\ntail\n`);
});

test('withoutFence keeps a gap that does not touch the block', () => {
  const txt = `a\n\n\n\nb\n${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\nc\n`;
  assert.equal(FENCE.withoutFence(txt), 'a\n\n\n\nb\nc\n');
});

test('Codex uninstall keeps blank-line runs elsewhere in AGENTS.md', () => {
  const home = path.resolve('home');
  const md = under(home, '.codex', 'AGENTS.md');
  makeDir(path.dirname(md), { recursive: true });
  writeText(md, `${FAR_GAP}\n${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\nend\n`);
  const r = runCLI(['--uninstall', '--only', 'codex'], { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home });
  assert.equal(r.status, 0, r.out);
  assert.equal(readText(md), `${FAR_GAP}\nend\n`);
});

// ── 2. Gemini extension lists are matched by header ──────────────────────────

test('Gemini list match needs the extension header, not a substring', () => {
  assert.ok(ENV.GEMINI_LISTED.test('\u2713 puritanical (4.0.0)\n Path: /x\n'));
  assert.ok(ENV.GEMINI_LISTED.test('puritanical (4.0.0)'));
  assert.ok(ENV.GEMINI_LISTED.test('puritanical\n'));
  assert.ok(!ENV.GEMINI_LISTED.test('\u2713 puritanical-tools (1.0.0)\n'));
  assert.ok(!ENV.GEMINI_LISTED.test('\u2713 my-puritanical (1.0.0)\n Path: /puritanical\n'));
  assert.ok(ENV.GEMINI_OLD_LISTED.test('\u2713 chisle (3.0.0)\n'));
  assert.ok(!ENV.GEMINI_OLD_LISTED.test('\u2713 chisle-extra (1.0.0)\n'));
});

// ── 3. non-command hooks survive ─────────────────────────────────────────────

test('validateHookFields keeps non-command hooks and drops malformed ones', () => {
  const prompt = { type: 'prompt', prompt: 'check this' };
  const s = { hooks: { Stop: [{ hooks: [prompt, { type: 'command' }, null, { prompt: 'no type' }] }] } };
  S.validateHookFields(s);
  assert.deepEqual(s.hooks.Stop, [{ hooks: [prompt] }]);
});

test('removeHooks removes only our hook objects from a shared entry', () => {
  const mine = { type: 'command', command: 'node /x/puritanical-activate.js' };
  const theirs = { type: 'command', command: 'node /other/keep.js' };
  const prompt = { type: 'prompt', prompt: 'keep me' };
  const s = { hooks: { SessionStart: [{ matcher: 'startup', hooks: [mine, theirs, prompt] }] } };
  assert.equal(S.removeHooks(s, 'puritanical-'), 1);
  assert.deepEqual(s.hooks.SessionStart, [{ matcher: 'startup', hooks: [theirs, prompt] }]);
});

test('removeHooks drops an entry once none of its hooks remain', () => {
  const s = { hooks: { SessionStart: [{ matcher: 'startup', hooks: [{ type: 'command', command: 'node /x/puritanical-a.js' }] }] } };
  assert.equal(S.removeHooks(s, 'puritanical-'), 1);
  assert.equal(s.hooks, undefined);
});

// ── 4. an invalid settings.json stops the install before any file is written ─

test('Claude hook install writes nothing when settings.json is invalid', () => {
  const cfg = path.resolve('cfg');
  const home = path.resolve('home');
  const empty = path.resolve('empty-bin');
  makeDir(cfg); makeDir(home); makeDir(empty);
  writeText(under(cfg, 'settings.json'), '{ not json');
  const r = runCLI(['--only', 'claude', '--config-dir', cfg],
    { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, PATH: empty });
  assert.match(r.out, /unparseable/);
  assert.equal(exists(under(cfg, 'puritanical-hooks')), false);
  assert.equal(readText(under(cfg, 'settings.json')), '{ not json');
});
