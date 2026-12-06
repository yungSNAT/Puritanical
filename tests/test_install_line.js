#!/usr/bin/env node
/* global require -- Node.js runtime */
// Regression guard: npm 12 refuses to fetch a package from git unless
// `--allow-git` permits it (EALLOWGIT), so `npx github:yungSNAT/Puritanical`
// fails there. The README's install line is the source of truth; every other
// place that shows or prints the command must use the same form.
// Run: node --test tests/test_install_line.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readText, repoPath } = require('./helpers/sandbox');

const SPEC = 'github:yungSNAT/Puritanical';
// Also the form a test regex escapes, github:yungSNAT\/Puritanical.
const SPECS = /github:yungSNAT\\?\/Puritanical/g;
// CHANGELOG entries describe earlier releases as they shipped; this file names the old form.
const SKIP = new Set(['CHANGELOG.md', 'tests/test_install_line.js']);

function prefixBefore(text, at) {
  const start = text.lastIndexOf('npx', at);
  return start === -1 ? '' : text.slice(start, at);
}

const readme = readText(repoPath('README.md'));
const truth = prefixBefore(readme, readme.indexOf(SPEC));

test('the README install line lets npm 12 fetch the package from GitHub', () => {
  assert.equal(truth, 'npx --allow-git=root ');
});

test(`every tracked file shows ${SPEC} with the README's npx flags`, () => {
  const files = execFileSync('git', ['ls-files', '-z'], { cwd: repoPath(), encoding: 'utf8' })
    .split('\0')
    .filter(f => f && !SKIP.has(f) && !f.endsWith('.wasm'));
  const wrong = [];
  for (const file of files) {
    const text = readText(repoPath(...file.split('/')));
    for (const { index } of text.matchAll(SPECS)) {
      if (prefixBefore(text, index) !== truth) wrong.push(`${file}: ${text.slice(Math.max(0, index - 30), index + SPEC.length)}`);
    }
  }
  assert.deepEqual(wrong, []);
});

for (const [file, line] of [
  ['install.sh', 'exec npx -y --allow-git=root "github:${REPO}" -- "$@"'],
  ['install.ps1', '& npx -y --allow-git=root "github:$Repo" -- @args'],
]) {
  test(`${file} passes --allow-git=root to npx`, () => {
    assert.ok(readText(repoPath(file)).split(/\r?\n/).includes(line), line);
  });
}
