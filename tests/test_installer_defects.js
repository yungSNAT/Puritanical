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

// ── 5. MCP server launch: no shell for programs, escaped line for shims ──────

const NASTY = ['%PATH%', 'a" & calc & "', 'x y', '', '100%', '!x!', 'a^b'];

test('launchPlan spawns a Windows executable directly with literal arguments', () => {
  const find = () => 'C:\\tools\\server.exe';
  assert.deepEqual(CONFIG.launchPlan(['server', ...NASTY], true, find),
    { file: 'C:\\tools\\server.exe', args: NASTY, shell: false });
});

test('launchPlan leaves a missing Windows program to the spawn error', () => {
  assert.deepEqual(CONFIG.launchPlan(['nope', 'a'], true, () => null), { file: 'nope', args: ['a'], shell: false });
});

test('launchPlan spawns directly off Windows', () => {
  assert.deepEqual(CONFIG.launchPlan(['npx', ...NASTY], false, () => assert.fail('no lookup')),
    { file: 'npx', args: NASTY, shell: false });
});

test('launchPlan escapes % and quotes twice for a .cmd shim line', () => {
  const plan = CONFIG.launchPlan(['npx', '%PATH%', 'a" & calc & "', 'x y'], true, () => 'C:\\Program Files\\nodejs\\npx.cmd');
  assert.equal(plan.shell, true);
  assert.deepEqual(plan.args, []);
  // Each argument: Windows argv quoting, then every cmd metacharacter caret-escaped
  // twice (once for cmd.exe, once for the batch file's %*).
  assert.equal(plan.file, [
    '"C:\\Program Files\\nodejs\\npx.cmd"',
    '^^^"^^^%PATH^^^%^^^"',
    '^^^"a\\^^^" ^^^& calc ^^^& \\^^^"^^^"',
    '^^^"x y^^^"',
  ].join(' '));
});

test('findProgram applies PATHEXT and skips the extensionless npm script', () => {
  const have = new Set(['C:\\n\\npx', 'C:\\n\\npx.cmd', 'C:\\b\\tool.exe']);
  const exists1 = f => have.has(f);
  const ext = '.com;.exe;.bat;.cmd';
  assert.equal(CONFIG.findProgram('npx', 'C:\\x;C:\\n', ext, exists1), 'C:\\n\\npx.cmd');
  assert.equal(CONFIG.findProgram('tool', 'C:\\b', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('tool.exe', 'C:\\b', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('C:\\b\\tool', '', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('absent', 'C:\\b', ext, exists1), null);
});

test('findOnPath checks real files with the machine PATHEXT', () => {
  const was = process.env.PATHEXT;
  process.env.PATHEXT = '.js';
  try {
    const self = repoPath('hooks', 'puritanical-config.js');
    assert.equal(CONFIG.findOnPath(self), self);
    assert.equal(CONFIG.findOnPath(self + '.missing'), null);
  } finally {
    if (was === undefined) delete process.env.PATHEXT; else process.env.PATHEXT = was;
  }
});

test('quoteWin quotes % and cmd metacharacters', () => {
  assert.equal(CONFIG.quoteWin('%PATH%'), '"%PATH%"');
  assert.equal(CONFIG.quoteWin('plain'), 'plain');
});

test('a .cmd shim receives hostile arguments as literal text', { skip: process.platform !== 'win32' }, () => {
  const shim = path.resolve('shim.cmd');
  const echo = path.resolve('argv.js');
  writeText(echo, 'process.stdout.write(JSON.stringify(process.argv.slice(2)));');
  writeText(shim, `@echo off\r\n"${process.execPath}" "${echo}" %*\r\n`);
  const plan = CONFIG.launchPlan([shim, ...NASTY], true, f => f);
  const r = spawnSync(plan.file, plan.args, { shell: plan.shell, encoding: 'utf8', windowsHide: true }); // nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), NASTY);
});

test('an .exe server receives hostile arguments as literal text', { skip: process.platform !== 'win32' }, () => {
  const plan = CONFIG.launchPlan([process.execPath, '-e', 'process.stdout.write(JSON.stringify(process.argv.slice(1)))', ...NASTY],
    true, f => f);
  const r = spawnSync(plan.file, plan.args, { shell: plan.shell, encoding: 'utf8', windowsHide: true });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), NASTY);
});

// ── 6. --update keeps a project rule the user edited ─────────────────────────

const AGENTS = require('../bin/lib/agents');
const SHIPPED = require('../bin/lib/shipped-rules');

function updateRule(rule, label) {
  const lines = [];
  const results = { detected: 0, installed: [], skipped: [], failed: [] };
  const ctx = {
    say: () => {}, warn: () => {}, blankLine: () => {}, note: m => lines.push(m),
    opts: { dryRun: false, force: true, update: true }, results,
  };
  AGENTS.installProjectRule(ctx, { id: 'cursor', label, rule });
  return { lines, results };
}

const RULE = '.cursor/rules/puritanical.mdc';

test('--update keeps an edited project rule and says so', () => {
  makeDir('.cursor/rules', { recursive: true });
  writeText(RULE, 'my own rule\n');
  const { lines, results } = updateRule(RULE, 'Cursor');
  assert.equal(readText(RULE), 'my own rule\n');
  assert.deepEqual(results.skipped, [['cursor', 'edited']]);
  assert.match(lines.join('\n'), /kept .*puritanical\.mdc.*your edits/);
});

test('--update replaces a project rule that matches a released copy', () => {
  const stale = 'a released rule\r\n';
  SHIPPED.add(crypto.createHash('sha256').update(stale.replace(/\r/g, '')).digest('hex'));
  makeDir('.cursor/rules', { recursive: true });
  writeText(RULE, stale);
  const { results } = updateRule(RULE, 'Cursor');
  assert.equal(readText(RULE), readText(repoPath(RULE)));
  assert.deepEqual(results.installed, ['cursor']);
});

test('every project rule the repository ships is in the released list', () => {
  for (const rel of ['.cursor/rules/puritanical.mdc', '.windsurf/rules/puritanical.md', '.clinerules/puritanical.md',
    '.kiro/steering/puritanical.md', '.github/copilot-instructions.md', '.agents/rules/puritanical.md']) {
    const digest = crypto.createHash('sha256').update(fs.readFileSync(repoPath(rel), 'utf8').replace(/\r/g, '')).digest('hex');
    assert.ok(SHIPPED.has(digest), `${rel} is missing from bin/lib/shipped-rules.js (${digest})`);
  }
});
