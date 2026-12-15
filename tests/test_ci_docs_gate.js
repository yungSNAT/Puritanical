#!/usr/bin/env node
/* global Buffer, process, require -- Node.js runtime */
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
  if (process.platform !== 'win32') return '/bin/bash';
  for (const candidate of [
    'C:\\Program Files\\Git\\bin\\bash.exe',
    'C:\\Program Files\\Git\\usr\\bin\\bash.exe',
  ]) {
    if (exists(candidate)) return candidate;
  }
  return null;
}

const BASH = findBash();

function git(cwd, args, input) {
  const res = spawnSync('git', args, { // NOSONAR -- test helper runs git in an isolated temporary repository
    cwd,
    input,
    encoding: Buffer.isBuffer(input) ? undefined : 'utf8',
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
  const stderr = Buffer.isBuffer(res.stderr) ? res.stderr.toString('utf8') : res.stderr;
  const stdout = Buffer.isBuffer(res.stdout) ? res.stdout.toString('utf8') : res.stdout;
  assert.equal(res.status, 0, `git ${args.join(' ')} failed: ${stderr}`);
  return stdout.trim();
}

function writeRel(repoDir, relPath, content) {
  const full = under(repoDir, ...relPath.split('/'));
  makeDir(path.dirname(full), { recursive: true });
  writeText(full, content);
}

const SAMPLE_README = [
  '# Puritanical',
  '',
  'Badges line.',
  '',
  '## Proof',
  '',
  '- `npm test` and `codecov.yml`',
  '',
  '## Licence',
  '',
  'MIT',
  '',
].join('\n');

function initRepo(t) {
  const dir = tempRoot(t, 'puritanical-docs-gate-');
  git(dir, ['init', '-b', 'main']);
  git(dir, ['config', 'commit.gpgsign', 'false']);
  writeRel(dir, 'README.md', SAMPLE_README);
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
  const res = spawnSync(BASH, [scriptArg], { // NOSONAR -- runs the repository's fixed bash classifier script via an absolute bash path
    cwd,
    encoding: 'utf8',
    env: { ...process.env, ...envVars, GITHUB_OUTPUT: outArg },
  });
  assert.equal(res.status, 0, `detect-docs-only.sh failed: ${res.stderr || res.stdout}`);
  const output = readText(outFile).trim();
  remove(outFile, { force: true });
  return { output, stdout: res.stdout.trim() };
}

// Create a synthetic commit on top of parent using git plumbing so tests can
// exercise symlinks (120000), executable modes (100755), gitlinks (160000) and
// control/newline filenames identically on both Linux and Windows NTFS.
function plumbingCommit(dir, parent, mode, entryPath, content) {
  const oid = mode === '160000'
    ? parent
    : git(dir, ['hash-object', '-w', '--stdin'], content);
  const existing = git(dir, ['ls-tree', '-r', '-z', parent]);
  const index = under(dir, '.git', 'tmp-test-index');
  const env = { ...process.env, GIT_INDEX_FILE: index };
  const runGit = (args, stdin) => {
    const r = spawnSync('git', ['-c', 'core.protectNTFS=false', ...args], { // NOSONAR -- test helper runs git plumbing in an isolated temporary repository
      cwd: dir,
      input: stdin,
      encoding: 'utf8',
      env: {
        ...env,
        GIT_AUTHOR_NAME: 'Test',
        GIT_AUTHOR_EMAIL: 'test@example.com',
        GIT_COMMITTER_NAME: 'Test',
        GIT_COMMITTER_EMAIL: 'test@example.com',
        GIT_CONFIG_NOSYSTEM: '1',
        GIT_CONFIG_GLOBAL: process.platform === 'win32' ? 'NUL' : '/dev/null',
      },
    });
    assert.equal(r.status, 0, `git ${args.join(' ')} failed: ${r.stderr}`);
    return r.stdout.trim();
  };
  remove(index, { force: true });
  if (entryPath.includes('\n')) {
    const type = mode === '160000' ? 'commit' : 'blob';
    const baseEntries = runGit(['ls-tree', '-z', parent]);
    const tree = runGit(['mktree', '-z'], `${baseEntries}${baseEntries.endsWith('\0') ? '' : '\0'}${mode} ${type} ${oid}\t${entryPath}\0`);
    return runGit(['commit-tree', tree, '-p', parent, '-m', 'plumbing']);
  }
  runGit(['read-tree', parent]);
  runGit(['update-index', '--add', '--cacheinfo', `${mode},${oid},${entryPath}`]);
  const tree = runGit(['write-tree']);
  remove(index, { force: true });
  assert.ok(existing.length > 0);
  return runGit(['commit-tree', tree, '-p', parent, '-m', 'plumbing']);
}

test('workflows keep required check names, failure guards, audit independence and classifier self-guard', () => {
  const testYml = readText(repoPath('.github', 'workflows', 'test.yml'));
  const rustYml = readText(repoPath('.github', 'workflows', 'rust.yml'));
  assert.match(testYml, /\n {2}changes:\r?\n/);
  assert.match(testYml, /\n {2}test:\r?\n {4}needs: changes\r?\n {4}if: \$\{\{ !cancelled\(\) \}\}\r?\n/);
  assert.match(testYml, /\n {2}windows-installer:\r?\n {4}needs: changes\r?\n {4}if: \$\{\{ !cancelled\(\) && \(needs\.changes\.result != 'success' \|\| needs\.changes\.outputs\.docs_only != 'true'\) \}\}\r?\n/);
  assert.match(testYml, /\n {2}coverage:\r?\n {4}needs: \[changes, test\]\r?\n {4}if: \$\{\{ !cancelled\(\) \}\}\r?\n/);
  assert.match(testYml, /run_command: empty-upload/);
  assert.match(testYml, /-- \.github\/scripts \.github\/workflows\/test\.yml \.github\/workflows\/rust\.yml codecov\.yml/);
  assert.doesNotMatch(testYml, /paths-ignore:/);
  assert.match(rustYml, /\n {2}changes:\r?\n/);
  assert.match(rustYml, /-- \.github\/scripts \.github\/workflows\/test\.yml \.github\/workflows\/rust\.yml codecov\.yml/);
  assert.match(rustYml, /\n {2}audit:\r?\n {4}timeout-minutes: 15\r?\n/);
  assert.doesNotMatch(rustYml, /paths-ignore:/);
});

test('docs-only pull_request changes outside README Proof return docs_only=true', { skip: !BASH }, (t) => {
  const { dir, base } = initRepo(t);
  writeRel(dir, 'README.md', SAMPLE_README.replace('Badges line.', 'Badges updated.'));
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

test('README Proof section edits including trailing blank lines and embedded NULs fail closed', { skip: !BASH }, (t) => {
  const { dir, base } = initRepo(t);
  writeRel(dir, 'README.md', SAMPLE_README.replace('codecov.yml', 'missing-file.yml'));
  git(dir, ['add', 'README.md']);
  git(dir, ['commit', '-m', 'corrupt proof section']);
  const head = git(dir, ['rev-parse', 'HEAD']);
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: base, HEAD_SHA: head }).output,
    'docs_only=false',
  );

  // Trailing blank line change at EOF inside Proof section (no following ## heading).
  const { dir: eofDir, base: eofBase } = initRepo(t);
  const eofReadme = '# Puritanical\n\n## Proof\n\n- `npm test`\n';
  writeRel(eofDir, 'README.md', eofReadme);
  git(eofDir, ['add', 'README.md']);
  git(eofDir, ['commit', '-m', 'proof at eof']);
  const proofBase = git(eofDir, ['rev-parse', 'HEAD']);
  writeRel(eofDir, 'README.md', `${eofReadme}\n`);
  git(eofDir, ['add', 'README.md']);
  git(eofDir, ['commit', '-m', 'trailing blank line in proof']);
  const proofTrail = git(eofDir, ['rev-parse', 'HEAD']);
  assert.equal(
    runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: proofBase, HEAD_SHA: proofTrail }).output,
    'docs_only=false',
    'trailing blank line change inside Proof must fail closed',
  );

  // Unterminated lone CR at EOF inside Proof vs CRLF at EOF (S3): Rust str::lines()
  // keeps the lone CR (preventing is_path match) but strips CR before LF (exposing
  // `missing.md`), so appending LF at EOF must fail closed.
  const crBase = plumbingCommit(
    eofDir,
    proofBase,
    '100644',
    'README.md',
    '# Puritanical\n\n## Proof\n\n`missing.md\r',
  );
  const crlfHead = plumbingCommit(
    eofDir,
    crBase,
    '100644',
    'README.md',
    '# Puritanical\n\n## Proof\n\n`missing.md\r\n',
  );
  assert.equal(
    runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: crBase, HEAD_SHA: crlfHead }).output,
    'docs_only=false',
    'unterminated CR to CRLF transition inside Proof must fail closed',
  );

  // Embedded NUL byte outside Proof while Proof itself stays byte-identical (I5).
  const nulHead = plumbingCommit(
    eofDir,
    proofBase,
    '100644',
    'README.md',
    '# Puritanical\0\n\n## Proof\n\n- `npm test`\n',
  );
  assert.equal(
    runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: proofBase, HEAD_SHA: nulHead }).output,
    'docs_only=false',
    'embedded NUL byte outside Proof in README.md must fail closed',
  );

  // Failing wc, non-numeric wc, failing tr -d, premature read status 1, and invalid UTF-8
  // outside Proof must all fail closed (S10, S11, S12, I6).
  const toBashPath = p => (process.platform === 'win32' ? p.replace(/\\/g, '/') : p);
  const docEditHead = plumbingCommit(
    eofDir,
    proofBase,
    '100644',
    'README.md',
    '# Puritanical updated\n\n## Proof\n\n- `npm test`\n',
  );
  assert.equal(
    runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: proofBase, HEAD_SHA: docEditHead }).output,
    'docs_only=true',
    'baseline doc edit outside Proof must pass before fault injection',
  );

  for (const [label, name, body] of [
    ['failing wc', 'fail-wc.sh', 'wc() { return 1; }\n'],
    ['non-numeric wc output', 'bad-wc.sh', 'wc() { printf "not-a-number\\n"; }\n'],
    ['failing tr -d', 'fail-tr.sh', 'tr() { if [[ "$1" == "-d" ]]; then return 1; fi; command tr "$@"; }\n'],
  ]) {
    const shim = under(eofDir, name);
    writeText(shim, body);
    assert.equal(
      runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: proofBase, HEAD_SHA: docEditHead, BASH_ENV: toBashPath(shim) }).output,
      'docs_only=false',
      `${label} inside Proof extractor must fail closed`,
    );
  }

  // S11: premature read status 1 truncating differing Proof sections identically must fail closed.
  const proofDiffHead = plumbingCommit(
    eofDir,
    proofBase,
    '100644',
    'README.md',
    '# Puritanical\n\n## Proof\n\n- `missing-file.yml`\n',
  );
  const readShim = under(eofDir, 'fail-read.sh');
  writeText(
    readShim,
    'read() {\n'
      + '  if [[ "${!#}" == "line" ]]; then\n'
      + '    _rcnt=$(( ${_rcnt:-0} + 1 ))\n'
      + '    if [[ "$_rcnt" -gt 3 ]]; then\n'
      + '      line=""\n'
      + '      return 1\n'
      + '    fi\n'
      + '  fi\n'
      + '  builtin read "$@"\n'
      + '}\n',
  );
  assert.equal(
    runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: proofBase, HEAD_SHA: proofDiffHead, BASH_ENV: toBashPath(readShim) }).output,
    'docs_only=false',
    'premature read status 1 truncating differing Proof sections must fail closed',
  );

  // S12: repairing invalid UTF-8 outside an unchanged Proof containing a broken path must fail closed.
  const invalidUtf8Base = plumbingCommit(
    eofDir,
    proofBase,
    '100644',
    'README.md',
    Buffer.concat([Buffer.from('# Puritanical '), Buffer.from([0xff, 0xfe]), Buffer.from('\n\n## Proof\n\n- `missing.md`\n')]),
  );
  const validUtf8Head = plumbingCommit(
    eofDir,
    invalidUtf8Base,
    '100644',
    'README.md',
    '# Puritanical fixed\n\n## Proof\n\n- `missing.md`\n',
  );
  assert.equal(
    runGate(eofDir, { EVENT_NAME: 'pull_request', BASE_SHA: invalidUtf8Base, HEAD_SHA: validUtf8Head }).output,
    'docs_only=false',
    'invalid UTF-8 transition outside unchanged Proof must fail closed',
  );
  assert.ok(eofBase.length === 40);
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
    writeRel(dir, 'README.md', SAMPLE_README.replace('Badges line.', 'Badges changed.'));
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

test('symlinks, executable modes, gitlinks, deletions and renames fail closed to docs_only=false', { skip: !BASH }, (t) => {
  const { dir, base } = initRepo(t);

  const symHead = plumbingCommit(dir, base, '120000', 'docs/link.md', '../README.md');
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: base, HEAD_SHA: symHead }).output,
    'docs_only=false',
    'added symlink must run full CI',
  );

  const execAddHead = plumbingCommit(dir, base, '100755', 'docs/exec.md', '#!/bin/sh\n');
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: base, HEAD_SHA: execAddHead }).output,
    'docs_only=false',
    'added executable doc must run full CI',
  );

  const chmodHead = plumbingCommit(dir, base, '100755', 'docs/usage.md', 'usage\n');
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: base, HEAD_SHA: chmodHead }).output,
    'docs_only=false',
    'chmod +x on existing doc must run full CI',
  );

  const gitlinkHead = plumbingCommit(dir, base, '160000', 'docs/sub.md', '');
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: base, HEAD_SHA: gitlinkHead }).output,
    'docs_only=false',
    'gitlink entry must run full CI',
  );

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

test('criss-cross merge bases, diverged merge mode change, unrelated histories and newline filenames fail closed', { skip: !BASH }, (t) => {
  // Criss-cross merge with two merge bases (I3: treeBoth holds BOTH b1 and b2 so
  // neither merge base triggers a deletion, exercising multiple-base rejection directly).
  const { dir, base: a } = initRepo(t);
  const b1 = plumbingCommit(dir, a, '100644', 'docs/b1.md', 'b1\n');
  const b2 = plumbingCommit(dir, a, '100644', 'docs/b2.md', 'b2\n');
  const bothTmp = plumbingCommit(dir, b1, '100644', 'docs/b2.md', 'b2\n');
  const treeBoth = git(dir, ['rev-parse', `${bothTmp}^{tree}`]);
  const c1 = git(dir, ['commit-tree', treeBoth, '-p', b1, '-p', b2, '-m', 'c1']);
  const c2 = git(dir, ['commit-tree', treeBoth, '-p', b2, '-p', b1, '-m', 'c2']);
  const c2Doc = plumbingCommit(dir, c2, '100644', 'docs/only.md', 'doc\n');
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: c1, HEAD_SHA: c2Doc }).output,
    'docs_only=false',
    'multiple merge bases must run full CI',
  );

  // S8: main makes docs/usage.md executable (100755) while a diverged PR edits its content
  // as 100644; checked-out merge commit HEAD has 100755 and must fail closed.
  const mainExec = plumbingCommit(dir, a, '100755', 'docs/usage.md', 'usage\n');
  const prEdit = plumbingCommit(dir, a, '100644', 'docs/usage.md', 'usage updated\n');
  const mergedExec = plumbingCommit(dir, mainExec, '100755', 'docs/usage.md', 'usage updated\n');
  const mergedTree = git(dir, ['rev-parse', `${mergedExec}^{tree}`]);
  const prMergeCommit = git(dir, ['commit-tree', mergedTree, '-p', mainExec, '-p', prEdit, '-m', 'pr merge']);
  git(dir, ['checkout', '--detach', prMergeCommit]);
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: mainExec, HEAD_SHA: prEdit }).output,
    'docs_only=false',
    'concurrent mode change on base branch in PR merge commit must fail closed',
  );
  git(dir, ['checkout', 'main']);

  // Unrelated orphan history with valid SHAs (I1).
  const orphanTree = git(dir, ['rev-parse', `${a}^{tree}`]);
  const orphan = git(dir, ['commit-tree', orphanTree, '-m', 'orphan']);
  assert.equal(
    runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: a, HEAD_SHA: orphan }).output,
    'docs_only=false',
    'unrelated histories must run full CI',
  );

  // Filename containing a newline and GitHub workflow command syntax (S7).
  const injectedHead = plumbingCommit(dir, a, '100644', 'evil\n::error::injected.md', 'x\n');
  const injected = runGate(dir, { EVENT_NAME: 'pull_request', BASE_SHA: a, HEAD_SHA: injectedHead });
  assert.equal(injected.output, 'docs_only=false');
  assert.doesNotMatch(injected.stdout, /::error::/);
  assert.equal(injected.stdout.split('\n').length, 1);
});

test('non-PR events, missing commits, empty diffs and invalid SHAs fail closed', { skip: !BASH }, (t) => {
  const { dir, base } = initRepo(t);
  writeRel(dir, 'README.md', SAMPLE_README.replace('Badges line.', 'Push edit.'));
  git(dir, ['add', 'README.md']);
  git(dir, ['commit', '-m', 'doc edit']);
  const head = git(dir, ['rev-parse', 'HEAD']);

  for (const [label, envVars] of [
    ['push', { EVENT_NAME: 'push', BASE_SHA: base, HEAD_SHA: head }],
    ['schedule', { EVENT_NAME: 'schedule', BASE_SHA: base, HEAD_SHA: head }],
    ['workflow_dispatch', { EVENT_NAME: 'workflow_dispatch', BASE_SHA: base, HEAD_SHA: head }],
    ['missing SHA', { EVENT_NAME: 'pull_request', BASE_SHA: '1'.repeat(40), HEAD_SHA: head }],
    ['empty diff', { EVENT_NAME: 'pull_request', BASE_SHA: head, HEAD_SHA: head }],
    ['non-SHA', { EVENT_NAME: 'pull_request', BASE_SHA: 'not-a-sha', HEAD_SHA: head }],
  ]) {
    assert.equal(runGate(dir, envVars).output, 'docs_only=false', label);
  }
});
