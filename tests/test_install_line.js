#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Keep the launchers, help, documentation and generated artwork on the npm release.
// Run: node --test tests/test_install_line.js

const { spawnSync } = require('node:child_process');
const { test } = require('node:test');
const assert = require('node:assert/strict');
const {
  exists, linkStat, listDir, makeDir, readJson, readText, repoPath, tempRoot, under, writeText,
} = require('./helpers/sandbox');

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
  ['install.ps1', `& npx -y '${SPEC}' @forward`],
]) {
  test(`${file} forwards arguments directly to ${SPEC}`, () => {
    assert.ok(readText(repoPath(file)).split(/\r?\n/).includes(line), line);
  });
}

// npm's npx.ps1 evaluates the calling line again in its own scope, where @args is not ours.
// PATH holds only stand-ins and System32, so the published installer can never run here.
const where = name => spawnSync('where.exe', [name], { encoding: 'utf8' }).stdout.split(/\r?\n/)[0];
for (const shell of ['pwsh.exe', 'powershell.exe']) {
  test(`install.ps1 keeps every flag through npx.ps1 in ${shell}`, { skip: process.platform !== 'win32' }, t => {
    const root = tempRoot(t, 'puritanical-npx-');
    const bin = under(root, 'node_modules', 'npm', 'bin');
    const seen = under(root, 'seen.json');
    makeDir(bin, { recursive: true });
    writeText(under(root, 'npx.ps1'), readText(where('npx.cmd').replace(/\.cmd$/i, '.ps1')));
    writeText(under(root, 'install.ps1'), readText(repoPath('install.ps1')));
    writeText(under(root, 'node.cmd'), `@"${process.execPath}" %*\r\n`);
    writeText(under(bin, 'npm-prefix.js'), `console.log(${JSON.stringify(root)})`);
    writeText(under(bin, 'npx-cli.js'),
      `require('node:fs').writeFileSync(${JSON.stringify(seen)}, JSON.stringify(process.argv.slice(2)))`);

    const flags = ['--dry-run', '--only', 'codex', '--config-dir', 'a folder'];
    const args = ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', under(root, 'install.ps1'), ...flags];
    const { SystemRoot } = process.env;
    const run = spawnSync(where(shell), args, {
      cwd: root, encoding: 'utf8', timeout: 60000,
      env: {
        SystemRoot, PATH: `${root};${under(SystemRoot, 'System32')}`, PATHEXT: '.EXE;.CMD', TEMP: root, TMP: root,
        HOME: root, USERPROFILE: root, APPDATA: root, LOCALAPPDATA: root,
      },
    });
    assert.equal(run.status, 0, run.stderr);
    assert.deepEqual(readJson(seen), ['-y', SPEC, ...flags]);
  });
}
