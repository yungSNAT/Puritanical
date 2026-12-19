#!/usr/bin/env node
/* global require -- Node.js runtime */
// The cases/ suite: each invented bad/good pair cites a rule that
// skills/puritanical/SKILL.md states word for word, and its good side is
// smaller in non-blank lines, with no more files or package.json
// dependencies. It neither runs nor judges the code itself.
// Run: node --test tests/test_cases.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { listDir, readJson, readText, repoPath, under } = require('./helpers/sandbox');

const CASES = repoPath('cases');
const SKILL = readText(repoPath('skills', 'puritanical', 'SKILL.md'));
const NAMES = listDir(CASES).filter((name) => name !== 'README.md').sort();

function measure(dir) {
  const files = listDir(dir);
  const lines = files
    .map((f) => readText(under(dir, f)).split('\n').filter((l) => l.trim()).length)
    .reduce((a, b) => a + b, 0);
  const pkg = files.includes('package.json') ? readJson(under(dir, 'package.json')) : {};
  const deps = Object.keys({ ...pkg.dependencies, ...pkg.devDependencies }).length;
  return { lines, files: files.length, deps };
}

test('the suite holds 10 cases, each citing a different rule', () => {
  assert.equal(NAMES.length, 10);
  const rules = NAMES.map((name) => readJson(under(CASES, name, 'case.json')).rule);
  assert.equal(new Set(rules).size, 10);
});

for (const name of NAMES) {
  test(`${name}: cites a stated rule and its good side is smaller`, () => {
    const dir = under(CASES, name);
    assert.deepEqual(listDir(dir).sort(), ['bad', 'case.json', 'good']);
    const meta = readJson(under(dir, 'case.json'));
    assert.ok(meta.rule.length > 10 && SKILL.includes(meta.rule), `rule too short or not in SKILL.md: ${meta.rule}`);
    const measured = { bad: measure(under(dir, 'bad')), good: measure(under(dir, 'good')) };
    assert.deepEqual(measured, meta.expect);
    const { bad, good } = measured;
    assert.ok(good.lines > 0 && good.lines < bad.lines, `${name}: good must have fewer lines`);
    assert.ok(good.files <= bad.files && good.deps <= bad.deps, `${name}: good adds files or deps`);
  });
}

test('the index in cases/README.md matches the folders', () => {
  const rows = readText(under(CASES, 'README.md'))
    .split('\n')
    .filter((l) => l.startsWith('| ['))
    .map((l) => l.trimEnd());
  const expected = NAMES.map((name) => {
    const { rule, expect } = readJson(under(CASES, name, 'case.json'));
    return `| [${name}](${name}/) | ${rule} | ${expect.bad.lines} | ${expect.good.lines} |`;
  });
  assert.deepEqual(rows, expected);
});
