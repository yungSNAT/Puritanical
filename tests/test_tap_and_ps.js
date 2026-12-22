#!/usr/bin/env node
/* global require -- Node.js runtime */
// TAP directive preservation and PowerShell leading-redirection tests.
// Run: node --test tests/test_tap_and_ps.js

'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { filterCommand } = require('../hooks/puritanical-command-filters');
const {
  limitsFor,
  transform,
  processPayload,
} = require('../hooks/puritanical-compress-output');

const FULL = limitsFor('on');

test('node --test TAP: # SKIP and # TODO lines and diagnostics are kept', () => {
  const tap = [
    'TAP version 13',
    '# Subtest: pass 0', 'ok 1 - pass 0', '  ---', '  duration_ms: 0.1', '  ...',
    '# Subtest: pass 1', 'ok 2 - pass 1', '  ---', '  duration_ms: 0.1', '  ...',
    '# Subtest: pass 2', 'ok 3 - pass 2', '  ---', '  duration_ms: 0.1', '  ...',
    '# Subtest: pass 3', 'ok 4 - pass 3', '  ---', '  duration_ms: 0.1', '  ...',
    '# Subtest: pass 4', 'ok 5 - pass 4', '  ---', '  duration_ms: 0.1', '  ...',
    '# Subtest: skipped with reason', 'ok 6 - skipped with reason # SKIP needs network', '  ---', '  duration_ms: 0.0', '  ...',
    '# Subtest: skipped bare', 'ok 7 - skipped bare # SKIP', '  ---', '  duration_ms: 0.0', '  ...',
    '# Subtest: todo with reason', 'ok 8 - todo with reason # TODO not wired', '  ---', '  duration_ms: 0.0', '  ...',
    '# Subtest: todo bare', 'ok 9 - todo bare # TODO', '  ---', '  duration_ms: 0.0', '  ...',
    'ok 10 # SKIP no dash',
    'ok 11 - lower # skip lowercase',
    '1..11', '# tests 11', '# pass 5', '# skipped 4', '# todo 2',
  ].join('\n');
  const out = filterCommand('node --test --test-reporter=tap', tap);
  assert.ok(!/^ok [1-5] -/m.test(out));
  for (const expected of [
    'ok 6 - skipped with reason # SKIP needs network',
    'ok 7 - skipped bare # SKIP',
    'ok 8 - todo with reason # TODO not wired',
    'ok 9 - todo bare # TODO',
    'ok 10 # SKIP no dash',
    'ok 11 - lower # skip lowercase',
    'duration_ms: 0.0',
  ]) {
    assert.ok(out.includes(expected), `missing ${expected}`);
  }
  const spec = Array.from({ length: 8 }, (_, i) => `✔ pass ${i} (0.1ms)`).concat([
    '✔ skip case (0.1ms) # SKIP reason',
    '✔ todo case (0.1ms) # TODO later',
    'ℹ skipped 1',
  ]).join('\n');
  const specOut = filterCommand('node --test', spec);
  assert.ok(!specOut.includes('pass 0'));
  assert.ok(specOut.includes('✔ skip case (0.1ms) # SKIP reason'));
  assert.ok(specOut.includes('✔ todo case (0.1ms) # TODO later'));
});

test('processPayload keeps TAP # SKIP and # TODO lines on long node --test runs', () => {
  const lines = ['TAP version 13'];
  for (let i = 1; i <= 40; i += 1) {
    lines.push(`# Subtest: pass ${i}`, `ok ${i} - pass ${i}`, '  ---', '  duration_ms: 0.1', '  ...');
  }
  lines.push(
    '# Subtest: skip A', 'ok 41 - skip A # SKIP needs db', '  ---', '  duration_ms: 0.0', '  ...',
    '# Subtest: skip B', 'ok 42 - skip B # SKIP', '  ---', '  duration_ms: 0.0', '  ...',
    '# Subtest: todo C', 'ok 43 - todo C # TODO wip', '  ---', '  duration_ms: 0.0', '  ...',
    '1..43', '# tests 43', '# pass 40', '# skipped 2', '# todo 1',
  );
  const out = processPayload({
    tool_name: 'Bash',
    tool_input: { command: 'node --test --test-reporter=tap' },
    tool_response: { stdout: lines.join('\n'), stderr: '' },
  }, 'on');
  assert.ok(out && !/^ok 1 -/m.test(out));
  assert.ok(out.includes('ok 41 - skip A # SKIP needs db'));
  assert.ok(out.includes('ok 42 - skip B # SKIP'));
  assert.ok(out.includes('ok 43 - todo C # TODO wip'));
});

test('powershell tool skips command filters on leading redirections but keeps trailing ones', () => {
  const statusOut = [
    'On branch main',
    'Changes not staged for commit:',
    '  (use "git add <file>..." to update what will be committed)',
    '\tmodified:   src/a.js',
    '',
    'Untracked files:',
    '  (use "git add <file>..." to include in what will be committed)',
    '\tsrc/b.js',
  ].join('\n');
  for (const cmd of [
    '2>&1 git status',
    '>out.txt git status',
    '1>out.txt git status',
    '*>out.txt git status',
    'echo ok; 2>&1 git status',
    'echo ok && >out.txt git status',
  ]) {
    assert.equal(
      transform(statusOut, FULL, 'powershell', null, cmd),
      null,
      `leading redirection must disable command filter: ${cmd}`,
    );
  }
  const trailing = transform(statusOut, FULL, 'powershell', null, 'git status 2>&1');
  assert.equal(trailing, '* main\n M src/a.js\n?? src/b.js');
});
