#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Install then uninstall gives back each file byte for byte: Codex and
// OpenCode AGENTS.md and Claude's settings.json, whatever their line ends,
// indent and final newline.
// Run: node --test tests/test_uninstall_layout.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('path');
const isolateWorkingDirectory = require('./fixtures/working-directory');
const { makeDir, readText, runCLI: execCLI, under, writeText } = require('./helpers/sandbox');
const FENCE = require('../bin/lib/fence');

isolateWorkingDirectory();

const runCLI = (args, env) => execCLI(args, { env: { ...process.env, CI: '1', ...env } });

// LF and CRLF, each with and without a final newline, plus the edge cases.
const NOTES = ['', '\n', 'notes', 'notes\n', 'notes\n\n', '# a\n\nb\n\n\n', 'a\r\nb', 'a\r\nb\r\n', 'a\r\n\r\n'];

for (const [id, ...dir] of [['codex', '.codex'], ['opencode', '.config', 'opencode']]) {
  test(`${id}: install then uninstall leaves AGENTS.md byte-identical`, () => {
    const home = path.resolve('home');
    const md = under(home, ...dir, 'AGENTS.md');
    makeDir(path.dirname(md), { recursive: true });
    const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, XDG_CONFIG_HOME: '', OPENCODE_CONFIG_DIR: '', PATH: '' };
    for (const before of NOTES) {
      writeText(md, before);
      const on = runCLI(['--only', id], env);
      assert.equal(on.status, 0, on.out);
      assert.ok(readText(md).startsWith(before + (before ? '\n' : '') + FENCE.FENCE_BEGIN), JSON.stringify(before));
      const off = runCLI(['--uninstall', '--only', id], env);
      assert.equal(off.status, 0, off.out);
      assert.equal(readText(md), before, JSON.stringify(before));
    }
  });
}

test('withoutFence takes a block at the end with exactly the newline before it', () => {
  const block = `${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}`;
  assert.equal(FENCE.withoutFence(`notes\n${block}`), 'notes');
  assert.equal(FENCE.withoutFence(`${block}\n`), '');
  assert.equal(FENCE.withoutFence(`notes\n${block}\n\n`), 'notes\n\n');
});

test('older installs with indistinguishable endings keep one final newline', () => {
  // The old installer wrote these same bytes for notes with 0, 1 or 2 final newlines.
  const block = `${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\n`;
  assert.equal(FENCE.withoutFence(`notes\n\n${block}`), 'notes\n');
});

const USER = {
  model: 'opus',
  hooks: { SessionStart: [{ matcher: 'startup', hooks: [{ type: 'command', command: 'node /home/me/mine.js' }] }] },
  permissions: { allow: ['Bash(ls)'], deny: [] },
};

for (const indent of [0, 2, 4, '\t']) {
  for (const eol of ['\n', '\r\n']) {
    for (const last of [true, false]) {
      const name = `${JSON.stringify(indent)} indent, ${JSON.stringify(eol)} line ends, ${last ? 'with' : 'without'} a final newline`;
      test(`claude: install then uninstall leaves settings.json byte-identical (${name})`, () => {
        const cfg = path.resolve('cfg');
        const home = path.resolve('home');
        const empty = path.resolve('empty-bin');
        makeDir(cfg); makeDir(home); makeDir(empty);
        const settings = under(cfg, 'settings.json');
        const before = (JSON.stringify(USER, null, indent) + (last ? '\n' : '')).replace(/\n/g, eol);
        writeText(settings, before);
        const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, PATH: empty };
        const on = runCLI(['--only', 'claude', '--config-dir', cfg], env);
        assert.equal(on.status, 0, on.out);
        const installed = readText(settings);
        assert.match(installed, /puritanical-activate/);
        assert.equal(installed.endsWith('\n'), last);
        assert.equal(installed.includes('\r\n'), before.includes('\r\n'));
        const off = runCLI(['--uninstall', '--only', 'claude', '--config-dir', cfg], env);
        assert.equal(off.status, 0, off.out);
        assert.equal(readText(settings), before);
      });
    }
  }
}

test('settings writes keep multiple final line breaks', () => {
  const file = path.resolve('settings.json');
  const before = '{"model":"opus"}\r\n\r\n';
  writeText(file, before);
  require('../bin/lib/settings').writeSettings(file, JSON.parse(before));
  assert.equal(readText(file), before);
});

test('claude: a new settings.json gets 2 spaces, LF and a final newline', () => {
  const cfg = path.resolve('cfg');
  const home = path.resolve('home');
  const empty = path.resolve('empty-bin');
  makeDir(cfg); makeDir(home); makeDir(empty);
  const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, PATH: empty };
  assert.equal(runCLI(['--only', 'claude', '--config-dir', cfg], env).status, 0);
  const written = readText(under(cfg, 'settings.json'));
  assert.match(written, /^\{\n {2}"\S/);
  assert.ok(written.endsWith('}\n') && !written.includes('\r'));
});

test('codex: uninstall leaves an unclosed begin marker unchanged and reports it', () => {
  const home = path.resolve('codex-unclosed');
  const md = under(home, '.codex', 'AGENTS.md');
  makeDir(path.dirname(md), { recursive: true });
  const before = `notes\n${FENCE.FENCE_BEGIN}\nrules\n`;
  writeText(md, before);
  const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, PATH: '' };
  const off = runCLI(['--uninstall', '--only', 'codex'], env);
  assert.equal(off.status, 0, off.out);
  assert.match(off.out, /puritanical-begin marker with no puritanical-end/);
  assert.doesNotMatch(off.out, /removed puritanical block/);
  assert.equal(readText(md), before);
});
