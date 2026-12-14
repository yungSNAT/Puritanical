#!/usr/bin/env node
/* global Buffer, module, process, require -- Node.js runtime */
// puritanical — diff guard for test regressions: deleted assertions, skipped or
// isolated tests (.skip/.only/xit/#[ignore]) and swallowed errors.
// Prints at most one warning line. Deterministic, zero LLM, zero network.

const fs = require('fs');

const TEST_FILE = /(?:(?:^|\/)(?:tests?|__tests__|spec)\/|[._](?:test|spec)\.[^/]+$)/i;
const ASSERT_LINE = /\b(?:assert(?:_eq|_ne|_matches)?\b|expect ?\(|t\.(?:Error|Errorf|Fatal|Fatalf) ?\(|pytest\.raises ?\()/;
const SKIP_LINE = /\b(?:it|test|describe|context|suite)\.(?:skip|only) ?\(|\b(?:xit|xdescribe|fit|fdescribe) ?\(|#\[ ?ignore\b|@pytest\.mark\.skip\b|\bt\.Skip(?:Now|f)? ?\(/;
const CATCH_EMPTY = /\bcatch ?(?:\([^)]*\) ?)?\{ ?\}/;
const CATCH_OPEN = /\bcatch ?(?:\([^)]*\) ?)?\{$/;
const RUST_EMPTY_ERR = /\bif let Err\( ?_ ?\) = [^{;]+\{ ?\}/;
const RUST_EMPTY_ERR_OPEN = /\bif let Err\( ?_ ?\) = [^{;]+\{$/;
const COMMENT_LINE = /^\s*(?:\/\/|#(?![[!])|\/\*|\*|--)/;
const HUNK_HEADER = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/;

function normalizeSpaces(code) {
  return code.replace(/[ \t]+/g, ' ').trim();
}

function indentOf(code) {
  return code.length - code.trimStart().length;
}

function decodeGitPath(rawPath) {
  if (rawPath.length < 2 || !rawPath.startsWith('"') || !rawPath.endsWith('"')) {
    return rawPath;
  }
  const inner = rawPath.slice(1, -1);
  const esc = { t: 9, n: 10, r: 13, '"': 34, '\\': 92 };
  const bytes = [];
  for (let i = 0; i < inner.length; i += 1) {
    if (inner[i] === '\\' && i + 1 < inner.length) {
      const oct = inner.slice(i + 1, i + 4);
      if (/^[0-7]{3}$/.test(oct)) {
        bytes.push(Number.parseInt(oct, 8));
        i += 3;
      } else {
        const next = inner[i + 1];
        bytes.push(esc[next] ?? next.charCodeAt(0));
        i += 1;
      }
    } else {
      bytes.push(...Buffer.from(inner[i], 'utf8'));
    }
  }
  return Buffer.from(bytes).toString('utf8');
}

function isPyExcept(code) {
  const s = code.split('#', 1)[0].trim();
  return s === 'except:' || (s.startsWith('except ') && s.endsWith(':'));
}

function isPyExceptInlinePass(code) {
  const s = code.split('#', 1)[0].trim();
  if (!(s.startsWith('except:') || s.startsWith('except '))) return false;
  const colon = s.indexOf(':');
  if (colon < 0) return false;
  const body = s.slice(colon + 1).trim();
  return body === 'pass' || body === '...';
}

function isPyPass(code) {
  const s = code.split('#', 1)[0].trim();
  return s === 'pass' || s === '...';
}

function isSwallowedInline(compact) {
  return CATCH_EMPTY.test(compact) || RUST_EMPTY_ERR.test(compact);
}

function isSwallowedOpen(compact) {
  return CATCH_OPEN.test(compact) || RUST_EMPTY_ERR_OPEN.test(compact);
}

function isTestFile(file) {
  return TEST_FILE.test(file);
}

function flushHunk(file, removedAssertions, addedAssertions, record) {
  if (removedAssertions > addedAssertions) {
    record(file, 'deleted-assertion');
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
  let pendingPyExceptIndent = -1;
  let pendingEmptyBlock = false;
  let oldRem = 0;
  let newRem = 0;

  const resetHunk = () => {
    flushHunk(file, removedAssertions, addedAssertions, record);
    removedAssertions = 0;
    addedAssertions = 0;
    pendingPyExceptIndent = -1;
    pendingEmptyBlock = false;
  };

  const lines = String(diffText || '').split(/\r?\n/);
  for (const raw of lines) {
    if (oldRem === 0 && newRem === 0) {
      if (raw.startsWith('diff --git ')) {
        resetHunk();
        file = '';
        continue;
      }
      if (raw.startsWith('+++ ')) {
        resetHunk();
        const target = decodeGitPath(raw.slice(4).trim()).replace(/^b\//, '');
        file = target === '/dev/null' ? '' : target;
        continue;
      }
      const hunk = HUNK_HEADER.exec(raw);
      if (hunk) {
        resetHunk();
        oldRem = hunk[1] === undefined ? 1 : Number(hunk[1]);
        newRem = hunk[2] === undefined ? 1 : Number(hunk[2]);
        continue;
      }
      if (raw.startsWith('--- ')) continue;
    }

    if (raw.startsWith('\\')) continue;

    if (raw.startsWith('-')) {
      if (oldRem > 0) oldRem -= 1;
      if (!file) continue;
      const code = raw.slice(1);
      const compact = normalizeSpaces(code);
      if (isTestFile(file) && !COMMENT_LINE.test(code) && ASSERT_LINE.test(compact)) {
        removedAssertions += 1;
      }
      continue;
    }

    if (!raw.startsWith('+')) {
      if (oldRem > 0) oldRem -= 1;
      if (newRem > 0) newRem -= 1;
      pendingEmptyBlock = false;
      if (!file) continue;
      const code = raw.startsWith(' ') ? raw.slice(1) : raw;
      if (isPyExcept(code)) {
        pendingPyExceptIndent = indentOf(code);
      } else if (code.trim() !== '' && !COMMENT_LINE.test(code) && indentOf(code) <= pendingPyExceptIndent) {
        pendingPyExceptIndent = -1;
      }
      continue;
    }

    if (newRem > 0) newRem -= 1;
    if (!file) continue;

    const code = raw.slice(1);
    if (COMMENT_LINE.test(code)) continue;
    const compact = normalizeSpaces(code);

    if (isTestFile(file) && ASSERT_LINE.test(compact)) {
      addedAssertions += 1;
    }
    if (SKIP_LINE.test(compact)) {
      record(file, 'skipped-test');
    }
    const indent = indentOf(code);
    if (pendingEmptyBlock && compact === '}') {
      record(file, 'swallowed-error');
      pendingEmptyBlock = false;
    } else if (compact !== '') {
      pendingEmptyBlock = isSwallowedOpen(compact);
    }
    if (
      isSwallowedInline(compact) ||
      isPyExceptInlinePass(code) ||
      (pendingPyExceptIndent >= 0 && indent > pendingPyExceptIndent && isPyPass(code))
    ) {
      record(file, 'swallowed-error');
    }
    if (isPyExcept(code)) {
      pendingPyExceptIndent = indent;
    } else if (compact !== '' && indent <= pendingPyExceptIndent) {
      pendingPyExceptIndent = -1;
    }
  }

  resetHunk();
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
