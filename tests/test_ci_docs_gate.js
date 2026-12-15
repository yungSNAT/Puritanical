#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Tests the internal docs-only change-detection gate used by CI workflows.
// Run: node --test tests/test_ci_docs_gate.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const path = require('node:path');
const {
  exists, makeDir, readText, remove, repoPath, tempRoot, under, writeText,
} = require('./helpers/sandbox');

const SCRIPT = repoPath('.github', 'scripts', 'detect-docs-only.sh');

function findBash() {
  if (process.platform !== 'win32') return 'bash';
  for (const candidate of [
    'C:\\Program Files\\Git\\bin\\bash.exe',
    'C:\\Program Files\\Git\\usr\\bin\\bash.exe',
  ]) {
    if (exists(candidate)) return candidate;
  }
  return null;
}

const BASH = findBash();

function git(cwd, args) {
  const res = spawnSync('git', args, {
    cwd,
    encoding: 'utf8',
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: 'Test',
      GIT_AUTHOR_EMAIL: 'test@example.com',
      GIT_COMMITTER_NAME: 'Test',
      GIT_COMMITTER_EMAIL: 'test@example.com',
      GIT_CONFIG_NOSYSTEM: '1',
      GIT_CONFIG_GLOBAL: process.platform === 'win32' ? 'NUL' : '/dev/null',
    },
  });
  assert.equal(res.status, 0, `git ${args.join(' ')} failed: ${res.stderr}`);
  return res.stdout.trim();
}

function writeRel(repoDir, relPath, content) {
  const full = under(repoDir, ...relPath.split('/'));
  makeDir(path.dirname(full), { recursive: true });
  writeText(full, content);
}

function initRepo(t) {
  const dir = tempRoot(t, 'puritanical-docs-gate-');
  git(dir, ['init', '-b', 'main']);
  git(dir, ['config', 'commit.gpgsign', 'false']);
  writeRel(dir, 'README.md', '# Puritanical\n');
  writeRel(dir, 'docs/usage.md', 'usage\n');
  writeRel(dir, 'hooks/puritanical-run.js', 'module.exports = {};\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-m', 'init']);
  const base = git(dir, ['rev-parse', 'HEAD']);
  return { dir, base };
}

function runGate(cwd, envVars) {
  const outFile = under(cwd, '.gh-output');
  writeText(outFile, '');
  const scriptArg = process.platform === 'win32' ? SCRIPT.replace(/\\/g, '/') : SCRIPT;
  const outArg = process.platform === 'win32' ? outFile.replace(/\\/g, '/') : outFile;
  const res = spawnSync(BASH, [scriptArg], {
    cwd,
    encoding: 'utf8',
    env: { ...process.env, ...envVars, GITHUB_OUTPUT: outArg },
  });
  assert.equal(res.status, 0, `detect-docs-only.sh failed: ${res.stderr || res.stdout}`);
  const output = readText(outFile).trim();
  remove(outFile, { force: true });
  return { output, stdout: res.stdout.trim() };
}

test('workflows keep required check names without top-level pull_request path filters', () => {
  const testYml = readText(repoPath('.github', 'workflows', 'test.yml'));
  const rustYml = readText(repoPath('.github', 'workflows', 'rust.yml'));
  assert.match(testYml, /\n  changes:\r?\n/);
  assert.match(testYml, /\n  test:\r?\n    needs: changes\r?\n/);
  assert.match(testYml, /\n  windows-installer:\r?\n    needs: changes\r?\n/);
  assert.match(testYml, /\n  coverage:\r?\n    needs: \[changes, test\]\r?\n/);
  assert.match(testYml, /run_command: empty-upload/);
  assert.doesNotMatch(testYml, /paths-ignore:/);
  assert.match(rustYml, /\n  changes:\r?\n/);
  assert.doesNotMatch(rustYml, /paths-ignore:/);
});

test('docs-only pull_request changes return docs_only=true', { skip: !BASH }, (t) => {
  const { dir, base } = initRepo(t);
  writeRel(dir, 'README.md', '# Puritanical updated\n');
  writeRel(dir, 'docs/sub/guide.md', 'guide\n');
  writeRel(dir, 'PORTING.md', 'porting notes\n');
  writeRel(dir, '.github/ISSUE_TEMPLATE/bug.yml', 'name: Bug\n');
  writeRel(dir, '.github/assets/badges/codacy.svg', '<svg/>\n');
  writeRel(dir, 'assets/logo.svg', '<svg/>\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-m', 'docs update']);
  const head = git(dir, ['rev-parse', 'HEAD']);

  const { output } = runGate(dir, {
    EVENT_NAME: 'pull_request',
    BASE_SHA: base,
    HEAD_SHA: head,
  });
  assert.equal(output, 'docs_only=true');
});

test('shipped rules, generated readme art, code and workflows return docs_only=false', { skip: !BASH }, (t) => {
  const nonDocPaths = [
    'AGENTS.md',
    'GEMINI.md',
    'skills/puritanical/SKILL.md',
    '.cursor/rules/puritanical.mdc',
    'assets/readme/banner-dark.svg',
    '.github/workflows/test.yml',
    '.github/scripts/detect-docs-only.sh',
    'codecov.yml',
    'docs/script.js',
    'benchmarks/quality/README.md',
    'hooks/puritanical-run.js',
  ];
  for (const rel of nonDocPaths) {
    const { dir, base } = initRepo(t);
    writeRel(dir, 'README.md', '# change alongside\n');
    writeRel(dir, rel, 'changed\n');
    git(dir, ['add', '.']);
    git(dir, ['commit', '-m', `touch ${rel}`]);
    const head = git(dir, ['rev-parse', 'HEAD']);

    const { output } = runGate(dir, {
      EVENT_NAME: 'pull_request',
      BASE_SHA: base,
      HEAD_SHA: head,
    });
    assert.equal(output, 'docs_only=false', `expected docs_only=false for ${rel}`);
  }
});

test('deletions and code-to-doc renames fail closed to docs_only=false', { skip: !BASH }, (t) => {
  const { dir: delDir, base: delBase } = initRepo(t);
  git(delDir, ['rm', 'docs/usage.md']);
  git(delDir, ['commit', '-m', 'delete doc']);
  const delHead = git(delDir, ['rev-parse', 'HEAD']);
  assert.equal(
    runGate(delDir, { EVENT_NAME: 'pull_request', BASE_SHA: delBase, HEAD_SHA: delHead }).output,
    'docs_only=false',
  );

  const { dir: mvDir, base: mvBase } = initRepo(t);
  git(mvDir, ['mv', 'hooks/puritanical-run.js', 'docs/moved.md']);
  git(mvDir, ['commit', '-m', 'move code to docs']);
  const mvHead = git(mvDir, ['rev-parse', 'HEAD']);
  assert.equal(
    runGate(mvDir, { EVENT_NAME: 'pull_request', BASE_SHA: mvBase, HEAD_SHA: mvHead }).output,
    'docs_only=false',
  );
});

test('push events, zero SHAs, missing commits, empty diffs and non-PR events fail closed safely', { skip: !BASH }, (t) => {
  const { dir, base } = initRepo(t);
  writeRel(dir, 'README.md', '# push doc edit\n');
  git(dir, ['add', 'README.md']);
  git(dir, ['commit', '-m', 'doc push']);
  const head = git(dir, ['rev-parse', 'HEAD']);

  assert.equal(
    runGate(dir, { EVENT_NAME: 'push', BASE_SHA: base, HEAD_SHA: head }).output,
    'docs_only=true',
  );
  assert.equal(
    runGate(dir, { EVENT_NAME: 'push', BASE_SHA: '0'.repeat(40), HEAD_SHA: head }).output,
    'docs_only=false',
  );
  assert.equal(
    runGate(dir, { EVENT_NAME: 'schedule', BASE_SHA: base, HEAD_SHA: head }).output,
    'docs_only=false',
  );
  assert.equal(
    runGate(dir, { EVENT_NAME: 'workflow_dispatch', BASE_SHA: base, HEAD_SHA: head }).output,
    'docs_only=false',
  );
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: '1'.repeat(40), HEAD_SHA: head }).output,
    'docs_only=false',
  );
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: head, HEAD_SHA: head }).output,
    'docs_only=false',
  );
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: 'not-a-sha', HEAD_SHA: head }).output,
    'docs_only=false',
  );
});
