#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Tests for bin/lib/settings.js — the settings.json mutation logic.
// This touches real user config in production, so the merge/uninstall round
// trip must be airtight.
// Run: node --test tests/test_settings.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('path');
const fs = require('fs');
const isolateWorkingDirectory = require('./fixtures/working-directory');

const S = require('../bin/lib/settings.js');

isolateWorkingDirectory();

// ── stripJsonComments ────────────────────────────────────────────────────────

test('stripJsonComments removes // and /* */ but spares strings', () => {
  const src = '{\n  "a": 1, // line\n  /* block */ "b": "https://x", \n}';
  const out = S.stripJsonComments(src);
  const parsed = JSON.parse(out);
  assert.equal(parsed.a, 1);
  assert.equal(parsed.b, 'https://x'); // // inside string survived
});

test('readSettings parses JSONC with trailing commas', () => {
  fs.writeFileSync('settings.json', '{ "x": 1, /* c */ "y": 2, }');
  assert.deepEqual(S.readSettings('settings.json'), { x: 1, y: 2 });
});

test('readSettings returns {} for missing, null for garbage', () => {
  assert.deepEqual(S.readSettings('missing.json'), {});
  fs.writeFileSync('s.json', '{ this is not json at all ::: }');
  assert.equal(S.readSettings('s.json'), null);
});

test('stripJsonComments keeps an unterminated string to the end of the input', () => {
  assert.equal(S.stripJsonComments('{"a": "open // not a comment'), '{"a": "open // not a comment');
});

test('readSettings returns null for a path that is not a regular file', () => {
  fs.mkdirSync('settings-dir.json');
  assert.equal(S.readSettings('settings-dir.json'), null);
});

// ── addCommandHook idempotency ───────────────────────────────────────────────

test('addCommandHook adds once, second call is a no-op', () => {
  const s = {};
  const a = S.addCommandHook(s, 'SessionStart', { command: 'node /x/puritanical-activate.js', marker: 'puritanical-activate' });
  const b = S.addCommandHook(s, 'SessionStart', { command: 'node /x/puritanical-activate.js', marker: 'puritanical-activate' });
  assert.equal(a, true);
  assert.equal(b, false);
  assert.equal(s.hooks.SessionStart.length, 1);
});

test('addCommandHook preserves a foreign hook already present', () => {
  const s = { hooks: { SessionStart: [{ hooks: [{ type: 'command', command: 'node /other/thing.js' }] }] } };
  S.addCommandHook(s, 'SessionStart', { command: 'node /x/puritanical-activate.js', marker: 'puritanical-activate' });
  assert.equal(s.hooks.SessionStart.length, 2); // foreign one untouched
});

// ── removeHooks (uninstall) ──────────────────────────────────────────────────

test('removeHooks strips only puritanical entries, leaves foreign ones', () => {
  const s = { hooks: { SessionStart: [
    { hooks: [{ type: 'command', command: 'node /x/puritanical-activate.js' }] },
    { hooks: [{ type: 'command', command: 'node /other/keep.js' }] },
  ] } };
  const removed = S.removeHooks(s, 'puritanical-');
  assert.equal(removed, 1);
  assert.equal(s.hooks.SessionStart.length, 1);
  assert.match(s.hooks.SessionStart[0].hooks[0].command, /keep\.js/);
});

test('install then uninstall round-trips to original', () => {
  const original = { model: 'opus', hooks: { SessionStart: [{ hooks: [{ type: 'command', command: 'node /foo/bar.js' }] }] } };
  const s = JSON.parse(JSON.stringify(original));
  S.addCommandHook(s, 'SessionStart', { command: 'node /x/puritanical-activate.js', marker: 'puritanical-activate' });
  S.addCommandHook(s, 'UserPromptSubmit', { command: 'node /x/puritanical-mode-tracker.js', marker: 'puritanical-mode-tracker' });
  S.removeHooks(s, 'puritanical-');
  assert.deepEqual(s, original); // user's original config restored exactly
});

// ── validateHookFields ───────────────────────────────────────────────────────

test('validateHookFields drops malformed entries before write', () => {
  const s = { hooks: { SessionStart: [
    { hooks: [{ type: 'command', command: 'ok' }] },
    { hooks: [{ type: 'command' }] },          // missing command → drop
    { nope: true },                            // no hooks array → drop
  ] } };
  S.validateHookFields(s);
  assert.equal(s.hooks.SessionStart.length, 1);
});

// ── atomic write ─────────────────────────────────────────────────────────────

test('writeSettings produces valid JSON with trailing newline', () => {
  S.writeSettings('croft-manor.json', { a: 1 });
  const raw = fs.readFileSync('croft-manor.json', 'utf8');
  assert.ok(raw.endsWith('\n'));
  assert.deepEqual(JSON.parse(raw), { a: 1 });
});

test('writeSettings removes its temporary file when replacement fails', () => {
  fs.mkdirSync('settings.json');
  fs.writeFileSync('settings.json/original', 'preserve');
  assert.throws(() => S.writeSettings('settings.json', { a: 1 }));
  assert.deepEqual(fs.readdirSync('.'), ['settings.json']);
  assert.equal(fs.readFileSync('settings.json/original', 'utf8'), 'preserve');
});

test('readSettings preserves comma-brace sequences inside JSONC strings and drops trailing commas across comments', () => {
  const src = '{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"node x.js && echo \', }\'"}]}]},"esc":"a\\", }","slash":"a\\\\, ]","arr":[1, // trailing\n], /* block */ } // user comment';
  fs.writeFileSync('strings.jsonc', src);
  const parsed = S.readSettings('strings.jsonc');
  assert.equal(parsed.hooks.SessionStart[0].hooks[0].command, "node x.js && echo ', }'");
  assert.equal(parsed.esc, 'a", }');
  assert.equal(parsed.slash, 'a\\, ]');
  assert.deepEqual(parsed.arr, [1]);
  assert.equal(S.stripJsonComments('{"a": 1, /* }'), '{"a": 1, ');
  assert.throws(() => JSON.parse(S.stripJsonComments('[1,,]')));
});

test('writeSettings preserves a symlink to a regular file and refuses dangling or directory symlinks', (t) => {
  fs.mkdirSync('dotfiles');
  const realTarget = path.join('dotfiles', 'settings.json');
  fs.writeFileSync(realTarget, '{"a":1}\n'); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  try {
    fs.symlinkSync(realTarget, 'linked.json', 'file'); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  } catch (error) {
    if (error.code === 'EPERM' || error.code === 'EACCES') {
      t.skip('symlinks require elevated privileges on this host');
      return;
    }
    throw error;
  }
  S.writeSettings('linked.json', { a: 2 });
  assert.equal(fs.lstatSync('linked.json').isSymbolicLink(), true);
  assert.equal(fs.realpathSync('linked.json'), fs.realpathSync(realTarget)); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  assert.deepEqual(JSON.parse(fs.readFileSync(realTarget, 'utf8')), { a: 2 }); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  assert.deepEqual(fs.readdirSync('dotfiles'), ['settings.json']);

  fs.symlinkSync(path.join('dotfiles', 'missing.json'), 'dangling.json', 'file'); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  assert.throws(() => S.writeSettings('dangling.json', { a: 3 }), { code: 'ENOENT' });
  assert.equal(fs.lstatSync('dangling.json').isSymbolicLink(), true);
  assert.deepEqual(fs.readdirSync('dotfiles'), ['settings.json']);

  fs.symlinkSync('dotfiles', 'dirlink.json', process.platform === 'win32' ? 'junction' : 'dir');
  assert.throws(() => S.writeSettings('dirlink.json', { a: 4 }), /non-regular symlink target/);
  assert.equal(fs.lstatSync('dirlink.json').isSymbolicLink(), true);
  assert.deepEqual(fs.readdirSync('dotfiles'), ['settings.json']);
  assert.equal(fs.readdirSync('.').some(name => name.endsWith('.tmp')), false);
});
