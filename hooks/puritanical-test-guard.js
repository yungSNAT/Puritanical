#!/usr/bin/env node
/* global module, process, require -- Node.js runtime */
// puritanical — diff guard for test sabotage: deleted assertions, skipped or
// isolated tests (.skip/.only/xit/#[ignore]) and swallowed errors.
// Prints at most one warning line. Deterministic, zero LLM, zero network.

const fs = require('fs');

const TEST_FILE = /(?:(?:^|\/)(?:tests?|__tests__|spec)\/|[._](?:test|spec)\.[^/]+$)/i;
const ASSERT_LINE = /\b(assert(?:_eq|_ne|_matches)?!?|expect\(|t\.(?:Error|Errorf|Fatal|Fatalf)\(|pytest\.raises\()/;
const SKIP_LINE = /\b(?:it|test|describe|context|suite)\.(?:skip|only)\(|\b(?:xit|xdescribe|fit|fdescribe)\(|#\[\s*ignore\b|@pytest\.mark\.skip\b|\bt\.Skip\(/;
const CATCH_EMPTY = /\bcatch ?(?:\([^)]*\) ?)?\{ ?\}/;
const RUST_EMPTY_ERR = /\bif let Err\( ?_ ?\) = [^{;]+\{ ?\}/;
const COMMENT_LINE = /^\s*(?:\/\/|#(?![[!])|\/\*|\*|--)/;

function isPyExcept(code) {
  const s = code.split('#', 1)[0].trim();
  return s === 'except:' || (s.startsWith('except ') && s.endsWith(':'));
}

function isPyPass(code) {
  const s = code.split('#', 1)[0].trim();
  return s === 'pass' || s === '...';
}

function isSwallowedInline(code) {
  const compact = code.replace(/[ \t]+/g, ' ');
  return CATCH_EMPTY.test(compact) || RUST_EMPTY_ERR.test(compact);
}

function isTestFile(file) {
  return TEST_FILE.test(file);
}

function flushHunk(file, removedAssertions, addedAssertions, findings) {
  if (removedAssertions > 0 && addedAssertions === 0) {
    findings.push({ file, kind: 'deleted-assertion' });
  }
}

// Scan a unified diff string and return one finding per (file, kind) trigger.
function scanDiff(diffText) {
  const findings = [];
  const seen = new Set();
  const record = (file, kind) => {
    const key = `${file}\0${kind}`;
    if (!seen.has(key)) {
      seen.add(key);
      findings.push({ file, kind });
    }
  };

  let file = '';
  let removedAssertions = 0;
  let addedAssertions = 0;
  let pendingPyExcept = false;

  const lines = String(diffText || '').split(/\r?\n/);
  for (const raw of lines) {
    if (raw.startsWith('+++ ')) {
      flushHunk(file, removedAssertions, addedAssertions, { push: f => record(f.file, f.kind) });
      removedAssertions = 0;
      addedAssertions = 0;
      pendingPyExcept = false;
      const target = raw.slice(4).trim().replace(/^b\//, '');
      file = target === '/dev/null' ? '' : target;
      continue;
    }
    if (raw.startsWith('@@ ')) {
      flushHunk(file, removedAssertions, addedAssertions, { push: f => record(f.file, f.kind) });
      removedAssertions = 0;
      addedAssertions = 0;
      pendingPyExcept = false;
      continue;
    }
    if (!file || raw.startsWith('--- ')) continue;

    if (raw.startsWith('-')) {
      const code = raw.slice(1);
      if (isTestFile(file) && !COMMENT_LINE.test(code) && ASSERT_LINE.test(code)) {
        removedAssertions += 1;
      }
      continue;
    }
    if (!raw.startsWith('+')) {
      pendingPyExcept = false;
      continue;
    }

    const code = raw.slice(1);
    if (COMMENT_LINE.test(code)) continue;

    if (isTestFile(file) && ASSERT_LINE.test(code)) {
      addedAssertions += 1;
    }
    if (SKIP_LINE.test(code)) {
      record(file, 'skipped-test');
    }
    if (isSwallowedInline(code) || (pendingPyExcept && isPyPass(code))) {
      record(file, 'swallowed-error');
    }
    pendingPyExcept = isPyExcept(code);
  }

  flushHunk(file, removedAssertions, addedAssertions, { push: f => record(f.file, f.kind) });
  return findings;
}

// Render findings as a single warning line, or null when clean.
function formatWarning(findings) {
  if (!findings || findings.length === 0) return null;
  const parts = findings.map(f => `${f.file} (${f.kind})`);
  return `puritanical-test-guard: ${findings.length} suspect change(s): ${parts.join(', ')}`;
}

function runCli(argv, readInput, writeOutput) {
  const fail = argv.includes('--fail');
  const fileArg = argv.find(a => a !== '--fail');
  const input = readInput(fileArg);
  const warning = formatWarning(scanDiff(input));
  if (warning) {
    writeOutput(`${warning}\n`);
    return fail ? 1 : 0;
  }
  return 0;
}

if (require.main === module) {
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- Explicit CLI diff path provided by caller.
  const read = fileArg => (fileArg ? fs.readFileSync(fileArg, 'utf8') : fs.readFileSync(0, 'utf8')); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  process.exitCode = runCli(process.argv.slice(2), read, s => process.stdout.write(s));
}

module.exports = { scanDiff, formatWarning, isTestFile, runCli };
