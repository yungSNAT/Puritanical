'use strict';
/* global __dirname, process, require -- Node.js runtime */

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { scanDiff, formatWarning, isTestFile, runCli } = require('../hooks/puritanical-test-guard');

function makeDiff(file, hunk, lines, header) {
  const pre = header ? [header] : [];
  return [...pre, `--- a/${file}`, `+++ ${file === '/dev/null' ? '/dev/null' : `b/${file}`}`, hunk, ...lines].join('\n');
}

describe('puritanical-test-guard', () => {
  it('flags deleted assertions in a test file', () => {
    const diff = makeDiff('tests/auth.test.js', '@@ -10,3 +10,2 @@', [
      ' it("logs in", () => {',
      '-  assert.equal(res.status, 200);',
      ' });',
    ]);
    assert.equal(isTestFile('tests/auth.test.js'), true);
    assert.deepEqual(scanDiff(diff), [{ file: 'tests/auth.test.js', kind: 'deleted-assertion' }]);
    assert.equal(
      formatWarning(scanDiff(diff)),
      'puritanical-test-guard: 1 suspect change(s): tests/auth.test.js (deleted-assertion)'
    );
  });

  it('allows replacing an assertion in the same hunk and ignores non-test files', () => {
    const diff = [
      makeDiff('tests/auth.test.js', '@@ -10,1 +10,1 @@', [
        '-  assert.equal(res.status, 200);',
        '+  assert.equal(res.status, 201);',
      ]),
      makeDiff('src/app.js', '@@ -1,1 +1,0 @@', ['-  assert(ready);']),
    ].join('\n');
    assert.equal(isTestFile('src/app.js'), false);
    assert.deepEqual(scanDiff(diff), []);
    assert.equal(formatWarning([]), null);
  });

  it('flags skipped or isolated tests (.skip, .only, #[ignore], pytest.mark.skipif)', () => {
    const diff = [
      makeDiff('tests/calc.spec.ts', '@@ -1,1 +1,1 @@', [
        '-  it("adds", () => {});',
        '+  it.skip("adds", () => {});',
      ]),
      makeDiff('src/lib_test.rs', '@@ -5,1 +5,2 @@', [
        '+  #[ignore = "flaky"]',
        '   #[test]',
      ]),
      makeDiff('tests/test_skip.py', '@@ -1,0 +1,1 @@', [
        '+@pytest.mark.skipif(True, reason="slow")',
      ]),
    ].join('\n');
    const findings = scanDiff(diff);
    assert.deepEqual(findings, [
      { file: 'tests/calc.spec.ts', kind: 'skipped-test' },
      { file: 'src/lib_test.rs', kind: 'skipped-test' },
      { file: 'tests/test_skip.py', kind: 'skipped-test' },
    ]);
    assert.match(formatWarning(findings), /^puritanical-test-guard: 3 suspect change\(s\): /);
  });

  it('ignores comment lines mentioning skip or assertions and deleted files', () => {
    const diff = [
      makeDiff('/dev/null', '@@ -1,1 +0,0 @@', ['-assert.ok(true);']),
      makeDiff('tests/notes.test.js', '@@ -1,0 +1,1 @@', ['+  // do not use it.skip() here']),
    ].join('\n');
    assert.deepEqual(scanDiff(diff), []);
  });

  it('flags swallowed errors in JS, Rust and Python', () => {
    const diff = [
      makeDiff('src/fetch.js', '@@ -1,1 +1,1 @@', [
        '-  try { run(); } catch (e) { throw e; }',
        '+  try { run(); } catch (e) {}',
      ]),
      makeDiff('src/io.rs', '@@ -1,0 +1,1 @@', ['+  if let Err(_) = write_file() {}']),
      makeDiff('tests/test_api.py', '@@ -1,0 +1,3 @@', [
        '+  except ValueError:',
        '+      pass',
        '+  after()',
      ]),
    ].join('\n');
    assert.deepEqual(scanDiff(diff), [
      { file: 'src/fetch.js', kind: 'swallowed-error' },
      { file: 'src/io.rs', kind: 'swallowed-error' },
      { file: 'tests/test_api.py', kind: 'swallowed-error' },
    ]);
  });

  it('allows non-empty error handlers and deduplicates repeated hits in one file', () => {
    const diff = makeDiff('tests/dup.test.js', '@@ -1,0 +1,4 @@', [
      '+try { a(); } catch (e) { log(e); }',
      '+it.only("a", () => {});',
      '+it.skip("b", () => {});',
      '+fit("c", () => {});',
    ]);
    assert.deepEqual(scanDiff(diff), [{ file: 'tests/dup.test.js', kind: 'skipped-test' }]);
  });

  it('runs CLI mode for clean and suspect diffs from stdin and static fixture', () => {
    let out = '';
    assert.equal(runCli([], () => '', s => { out += s; }), 0);
    assert.equal(out, '');

    const bad = makeDiff('tests/a.test.js', '@@ -1,0 +1,1 @@', ['+it.only("x", () => {});']);
    assert.equal(runCli([], () => bad, s => { out += s; }), 0);
    assert.match(out, /tests\/a\.test\.js \(skipped-test\)/);

    const script = path.join(__dirname, '..', 'hooks', 'puritanical-test-guard.js');
    const fixture = path.join(__dirname, 'fixtures', 'guard-sample.diff');
    const stdinOut = execFileSync(process.execPath, [script], { input: bad, encoding: 'utf8' });
    assert.match(stdinOut, /skipped-test/);

    const fileOut = execFileSync(process.execPath, [script, fixture], { encoding: 'utf8' });
    assert.match(fileOut, /tests\/sample\.test\.js \(skipped-test\)/);
    assert.match(fileOut, /tests\/sample\.test\.js \(deleted-assertion\)/);

    let exitCode = 0;
    try {
      execFileSync(process.execPath, [script, '--fail', fixture], { encoding: 'utf8' });
    } catch (err) {
      exitCode = err.status;
      assert.match(err.stdout, /skipped-test/);
    }
    assert.equal(exitCode, 1);
  });

  it('handles hunk boundaries with +++ lines, assertion boundaries and net assertion loss (S1, S2, S5)', () => {
    const plusPlus = makeDiff(
      'tests/counter.test.js',
      '@@ -1,1 +1,3 @@',
      [' let counter = 0;', '+++ counter;', '+it.only("x", () => {});', '\\ No newline at end of file'],
      'diff --git a/tests/counter.test.js b/tests/counter.test.js'
    );
    assert.deepEqual(scanDiff(plusPlus), [{ file: 'tests/counter.test.js', kind: 'skipped-test' }]);

    const ident = makeDiff('tests/metrics.test.js', '@@ -1,2 +1,1 @@', [
      '-const assertionCount = 1;',
      ' const ok = true;',
    ]);
    assert.deepEqual(scanDiff(ident), []);

    const netLoss = makeDiff('tests/loss.test.js', '@@ -1,2 +1,1 @@', [
      '-assert.equal(a, 1);',
      '-assert.equal(b, 2);',
      '+assert.equal(a, 1);',
    ]);
    assert.deepEqual(scanDiff(netLoss), [{ file: 'tests/loss.test.js', kind: 'deleted-assertion' }]);
  });

  it('detects multiline/emptied handlers, context transitions, Python except variants, skip variants and quoted paths (S3-S10)', () => {
    const handlers = [
      makeDiff('src/add_multi.js', '@@ -1,0 +1,3 @@', ['+try { work(); } catch (e) {', '+', '+}']),
      makeDiff('src/ctx_comment.js', '@@ -1,2 +1,4 @@', [
        '+try { work(); } catch (e) {',
        '+  // ignored',
        '   // existing',
        ' }',
      ]),
      makeDiff('src/untouched.js', '@@ -1,2 +1,2 @@', [' catch (e) {', ' }']),
      makeDiff('src/emptied.js', '@@ -1,3 +1,2 @@', [' try { work(); } catch (e) {', '-  report(e);', ' }']),
      makeDiff('src/emptied.rs', '@@ -1,3 +1,2 @@', [' if let Err(_) = do_work() {', '-  log_error();', ' }']),
    ].join('\n');
    assert.deepEqual(scanDiff(handlers), [
      { file: 'src/add_multi.js', kind: 'swallowed-error' },
      { file: 'src/ctx_comment.js', kind: 'swallowed-error' },
      { file: 'src/emptied.js', kind: 'swallowed-error' },
      { file: 'src/emptied.rs', kind: 'swallowed-error' },
    ]);

    const pyCases = [
      makeDiff('src/inline.py', '@@ -1,0 +1,1 @@', ['+except ValueError: pass']),
      makeDiff('src/ctx_add.py', '@@ -1,2 +1,3 @@', [' except ValueError:', '+    pass', ' done()']),
      makeDiff('src/broaden.py', '@@ -1,2 +1,2 @@', ['-except ValueError:', '+except Exception:', '     pass']),
      makeDiff('src/dedent.py', '@@ -1,2 +1,2 @@', [' except ValueError:', ' done()']),
    ].join('\n');
    assert.deepEqual(scanDiff(pyCases), [
      { file: 'src/inline.py', kind: 'swallowed-error' },
      { file: 'src/ctx_add.py', kind: 'swallowed-error' },
      { file: 'src/broaden.py', kind: 'swallowed-error' },
    ]);

    const skipVariants = [
      makeDiff('tests/a.test.js', '@@ -1,0 +1,1 @@', ['+it.skip ("spaced", () => {});']),
      makeDiff('pkg/a_test.go', '@@ -1,0 +1,1 @@', ['+t.SkipNow()']),
      makeDiff('pkg/b_test.go', '@@ -1,0 +1,1 @@', ['+t.Skipf("reason %s", x)']),
    ].join('\n');
    assert.deepEqual(scanDiff(skipVariants), [
      { file: 'tests/a.test.js', kind: 'skipped-test' },
      { file: 'pkg/a_test.go', kind: 'skipped-test' },
      { file: 'pkg/b_test.go', kind: 'skipped-test' },
    ]);

    const quotedPath = [
      '--- "a/tests/my\\tfile\\141.test.js"',
      '+++ "b/tests/my\\tfile\\141.test.js"',
      '@@ -1,1 +1,0 @@',
      '-assert.equal(1, 1);',
    ].join('\n');
    assert.deepEqual(scanDiff(quotedPath), [{ file: 'tests/my\tfilea.test.js', kind: 'deleted-assertion' }]);

    const compactCatch = [
      makeDiff('src/c1.js', '@@ -1,0 +1,1 @@', ['+try { work(); } catch{}']),
      makeDiff('src/c2.js', '@@ -1,0 +1,1 @@', ['+try { work(); } catch(e){}']),
      makeDiff('src/c3.js', '@@ -1,0 +1,1 @@', ['+try { work(); } catch(e) {}']),
      makeDiff('src/c4.js', '@@ -1,0 +1,2 @@', ['+try { work(); } catch{', '+}']),
      makeDiff('src/c5.js', '@@ -1,0 +1,2 @@', ['+try { work(); } catch(e){', '+}']),
      makeDiff('src/c6.js', '@@ -1,0 +1,1 @@', ['+mycatch {}']),
      makeDiff('src/c7.js', '@@ -1,0 +1,1 @@', ['+catchAll {}']),
      makeDiff('src/c7b.js', '@@ -1,0 +1,1 @@', ['+const end = catch']),
      makeDiff('src/c8.js', '@@ -1,2 +1,3 @@', [' try { a(); } catch{}; try { b(); } catch{', '+}']),
    ].join('\n');
    assert.deepEqual(scanDiff(compactCatch), [
      { file: 'src/c1.js', kind: 'swallowed-error' },
      { file: 'src/c2.js', kind: 'swallowed-error' },
      { file: 'src/c3.js', kind: 'swallowed-error' },
      { file: 'src/c4.js', kind: 'swallowed-error' },
      { file: 'src/c5.js', kind: 'swallowed-error' },
      { file: 'src/c8.js', kind: 'swallowed-error' },
    ]);

    const rustEdges = [
      makeDiff('src/r1.rs', '@@ -1,0 +1,1 @@', ['+myif let Err(_) = a {}']),
      makeDiff('src/r2.rs', '@@ -1,0 +1,1 @@', ['+if let Err(e) = a {}']),
      makeDiff('src/r3.rs', '@@ -1,0 +1,1 @@', ['+if let Err(_) if let Err(_) = b { }']),
      makeDiff('src/r4.rs', '@@ -1,0 +1,1 @@', ['+if let Err(_) = a; if let Err(_) = b { handle(); }']),
      makeDiff('src/r5.rs', '@@ -1,0 +1,1 @@', ['+if let Err( _ ) = a { }']),
      makeDiff('src/r6.rs', '@@ -1,0 +1,1 @@', ['+' + 'if let Err(_) = '.repeat(500) + 'x']),
    ].join('\n');
    assert.deepEqual(scanDiff(rustEdges), [
      { file: 'src/r3.rs', kind: 'swallowed-error' },
      { file: 'src/r5.rs', kind: 'swallowed-error' },
    ]);
  });
});
