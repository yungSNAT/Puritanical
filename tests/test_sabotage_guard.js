'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const os = require('node:os');
const { execFileSync } = require('node:child_process');
const { scanDiff, formatWarning, isTestFile, runCli } = require('../hooks/puritanical-test-guard');

describe('puritanical-test-guard', () => {
  it('flags deleted assertions in a test file', () => {
    const diff = [
      'diff --git a/tests/auth.test.js b/tests/auth.test.js',
      '--- a/tests/auth.test.js',
      '+++ b/tests/auth.test.js',
      '@@ -10,3 +10,2 @@',
      '   const res = login("bad");',
      '-  assert.equal(res.status, 401);',
      '   return res;',
    ].join('\n');
    const findings = scanDiff(diff);
    assert.deepEqual(findings, [{ file: 'tests/auth.test.js', kind: 'deleted-assertion' }]);
    assert.equal(
      formatWarning(findings),
      'puritanical-test-guard: 1 suspect change(s): tests/auth.test.js (deleted-assertion)'
    );
  });

  it('allows replacing an assertion in the same hunk and ignores non-test files', () => {
    const replaced = [
      '--- a/tests/auth.test.js',
      '+++ b/tests/auth.test.js',
      '@@ -10,2 +10,2 @@',
      '-  assert.equal(res.status, 401);',
      '+  assert.strictEqual(res.status, 401);',
    ].join('\n');
    assert.deepEqual(scanDiff(replaced), []);
    assert.equal(formatWarning([]), null);

    const nonTest = [
      '--- a/src/auth.js',
      '+++ b/src/auth.js',
      '@@ -1,2 +1,1 @@',
      '-  assert(x > 0);',
      '+  if (x <= 0) throw new RangeError("x");',
    ].join('\n');
    assert.deepEqual(scanDiff(nonTest), []);
    assert.equal(isTestFile('src/auth.js'), false);
    assert.equal(isTestFile('tests/auth.test.js'), true);
  });

  it('flags skipped or isolated tests (.skip, .only, #[ignore])', () => {
    const diff = [
      '--- a/tests/calc.spec.ts',
      '+++ b/tests/calc.spec.ts',
      '@@ -1,2 +1,2 @@',
      '-  it("adds", () => {});',
      '+  it.skip("adds", () => {});',
      '--- a/src/lib_test.rs',
      '+++ b/src/lib_test.rs',
      '@@ -5,1 +5,2 @@',
      '+  #[ignore = "flaky"]',
      '   #[test]',
    ].join('\n');
    const findings = scanDiff(diff);
    assert.deepEqual(findings, [
      { file: 'tests/calc.spec.ts', kind: 'skipped-test' },
      { file: 'src/lib_test.rs', kind: 'skipped-test' },
    ]);
    assert.match(formatWarning(findings), /^puritanical-test-guard: 2 suspect change\(s\): /);
  });

  it('ignores comment lines mentioning skip or assertions and deleted files', () => {
    const diff = [
      '--- a/tests/old.test.js',
      '+++ /dev/null',
      '@@ -1,1 +0,0 @@',
      '-assert.ok(true);',
      '--- a/tests/notes.test.js',
      '+++ b/tests/notes.test.js',
      '@@ -1,1 +1,2 @@',
      '+  // do not use it.skip() here',
    ].join('\n');
    assert.deepEqual(scanDiff(diff), []);
  });

  it('flags swallowed errors in JS, Rust and Python', () => {
    const diff = [
      '--- a/src/fetch.js',
      '+++ b/src/fetch.js',
      '@@ -1,2 +1,2 @@',
      '-  try { run(); } catch (e) { throw e; }',
      '+  try { run(); } catch (e) {}',
      '--- a/src/io.rs',
      '+++ b/src/io.rs',
      '@@ -1,1 +1,1 @@',
      '+  if let Err(_) = write_file() {}',
      '--- a/tests/test_api.py',
      '+++ b/tests/test_api.py',
      '@@ -1,1 +1,3 @@',
      '+  except ValueError:',
      '+      pass',
    ].join('\n');
    const findings = scanDiff(diff);
    assert.deepEqual(findings, [
      { file: 'src/fetch.js', kind: 'swallowed-error' },
      { file: 'src/io.rs', kind: 'swallowed-error' },
      { file: 'tests/test_api.py', kind: 'swallowed-error' },
    ]);
  });

  it('allows non-empty error handlers and deduplicates repeated hits in one file', () => {
    const diff = [
      '--- a/src/fetch.js',
      '+++ b/src/fetch.js',
      '@@ -1,1 +1,4 @@',
      '+  try { a(); } catch (e) { log(e); }',
      '+  try { b(); } catch {}',
      '+  try { c(); } catch {}',
    ].join('\n');
    assert.deepEqual(scanDiff(diff), [{ file: 'src/fetch.js', kind: 'swallowed-error' }]);
    assert.deepEqual(scanDiff(''), []);
  });

  it('runs CLI mode for clean and suspect diffs from stdin and file', () => {
    let out = '';
    assert.equal(runCli([], () => '', s => { out += s; }), 0);
    assert.equal(out, '');

    const bad = '--- a/tests/a.test.js\n+++ b/tests/a.test.js\n@@ -1,1 +1,1 @@\n+it.only("x", () => {});\n';
    assert.equal(runCli([], () => bad, s => { out += s; }), 0);
    assert.match(out, /tests\/a\.test\.js \(skipped-test\)/);

    const script = path.join(__dirname, '..', 'hooks', 'puritanical-test-guard.js');
    const stdinOut = execFileSync(process.execPath, [script], { input: bad, encoding: 'utf8' });
    assert.match(stdinOut, /skipped-test/);

    const tmp = path.join(os.tmpdir(), `pur-guard-${process.pid}.diff`);
    fs.writeFileSync(tmp, bad, 'utf8');
    try {
      let exitCode = 0;
      try {
        execFileSync(process.execPath, [script, '--fail', tmp], { encoding: 'utf8' });
      } catch (err) {
        exitCode = err.status;
        assert.match(err.stdout, /skipped-test/);
      }
      assert.equal(exitCode, 1);
    } finally {
      fs.unlinkSync(tmp);
    }
  });
});
