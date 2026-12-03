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
