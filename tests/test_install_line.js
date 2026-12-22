#!/usr/bin/env node
/* global require -- Node.js runtime */
// Keep the launchers, help, documentation and generated artwork on the npm release.
// Run: node --test tests/test_install_line.js

const { spawnSync } = require('node:child_process');
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { exists, linkStat, listDir, readText, repoPath } = require('./helpers/sandbox');

const SPEC = require('../package.json').name + '@latest';
// CHANGELOG entries describe earlier releases as they shipped; this file names the old form.
const SKIP = new Set(['CHANGELOG.md', 'tests/test_install_line.js']);
const SKIP_DIRS = new Set(['.git', 'node_modules', 'target']);

test('the install and update guides use the published npm package', () => {
  for (const file of ['README.md', 'INSTALL.md', 'docs/usage.md']) {
    assert.ok(readText(repoPath(file)).includes(`npx ${SPEC} --update`), file);
  }
  assert.ok(readText(repoPath('README.md')).includes(`npx ${SPEC} --only codex`));
});

// Every file in the checkout, as repository-relative paths.
function walk(parts = []) {
  return listDir(repoPath(...parts)).flatMap(name => {
    if (SKIP_DIRS.has(name)) return [];
    const child = [...parts, name];
    const stat = linkStat(repoPath(...child));
    if (stat.isDirectory()) return walk(child);
    return stat.isFile() ? [child.join('/')] : [];
  });
}

function repoFiles() {
  if (exists(repoPath('.git'))) {
    const r = spawnSync('git', ['ls-files', '-z'], { cwd: repoPath(), encoding: 'utf8' });
    if (r.status === 0 && !r.error) return r.stdout.split('\0').filter(Boolean);
  }
  return walk();
}

test('no installer example fetches the development branch or enables Git dependencies', () => {
  const files = repoFiles().filter(f => !SKIP.has(f) && !f.endsWith('.wasm'));
  const wrong = [];
  for (const file of files) {
    const text = readText(repoPath(...file.split('/'))).replaceAll('\\/', '/');
    if (/github:yungSNAT\/Puritanical|--allow-git=root|Puritanical\/main\/install\.(?:sh|ps1)/i.test(text)) wrong.push(file);
  }
  assert.deepEqual(wrong, []);
});

for (const [file, line] of [
  ['install.sh', `exec npx -y ${SPEC} "$@"`],
  ['install.ps1', `& npx -y '${SPEC}' @args`],
]) {
  test(`${file} forwards arguments directly to ${SPEC}`, () => {
    assert.ok(readText(repoPath(file)).split(/\r?\n/).includes(line), line);
  });
}
