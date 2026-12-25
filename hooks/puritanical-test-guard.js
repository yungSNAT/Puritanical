#!/usr/bin/env node
/* global Buffer, module, process, require -- Node.js runtime */
// puritanical — diff guard for test regressions: deleted assertions, skipped or
// isolated tests (.skip/.only/xit/#[ignore]) and swallowed errors.
// Prints at most one warning line. Deterministic, zero LLM, zero network.

const fs = require('fs');

const ASSERT_LINE = /\b(?:assert(?:_eq|_ne|_matches)?\b|expect ?\(|t\.(?:Error|Errorf|Fatal|Fatalf) ?\(|pytest\.raises ?\()/;
const SKIP_LINE = /\b(?:it|test|describe|context|suite)\.(?:skip|only) ?\(|\b(?:xit|xdescribe|fit|fdescribe) ?\(|#\[ ?ignore\b|@pytest\.mark\.skip(?:if)?\b|\bt\.Skip(?:Now|f)? ?\(/;
const RUST_ERR_PREFIX = 'if let Err(';
const WORD_CHAR = /\w/;
const COMMENT_LINE = /^\s*(?:\/\/|#(?![[!])|\/\*|\*|--)/;
const TEST_DIRS = new Set(['test', 'tests', '__tests__', 'spec']);
const ESC_MAP = new Map([
  ['t', 9],
  ['n', 10],
  ['r', 13],
  ['"', 34],
  ['\\', 92],
]);

function normalizeSpaces(code) {
  return code.replace(/[ \t]+/g, ' ').trim();
}

function indentOf(code) {
  return code.length - code.trimStart().length;
}

function parseHunkCount(token) {
  const comma = token.indexOf(',');
  if (comma < 0) return 1;
  const n = Number(token.slice(comma + 1));
  return Number.isFinite(n) && n >= 0 ? n : null;
}

function parseHunkHeader(raw) {
  if (!raw.startsWith('@@ ')) return null;
  const parts = raw.split(' ');
  if (parts.length < 4 || parts[3] !== '@@') return null;
  if (!parts[1].startsWith('-') || !parts[2].startsWith('+')) return null;
  const oldRem = parseHunkCount(parts[1].slice(1));
  const newRem = parseHunkCount(parts[2].slice(1));
  return oldRem !== null && newRem !== null ? { oldRem, newRem } : null;
}

function decodeGitPath(rawPath) {
  if (rawPath.length < 2 || !rawPath.startsWith('"') || !rawPath.endsWith('"')) {
    return rawPath;
  }
  const inner = rawPath.slice(1, -1);
  const bytes = [];
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner.charAt(i);
    if (ch === '\\' && i + 1 < inner.length) {
      const oct = inner.slice(i + 1, i + 4);
      if (/^[0-7]{3}$/.test(oct)) {
        bytes.push(Number.parseInt(oct, 8));
        i += 3;
      } else {
        const next = inner.charAt(i + 1);
        bytes.push(ESC_MAP.get(next) ?? next.charCodeAt(0));
        i += 1;
      }
    } else {
      bytes.push(...Buffer.from(ch, 'utf8'));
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

function isIdentChar(ch) {
  return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch === '_' || ch === '$';
}

function skipSpaces(s, i) {
  let cur = i;
  while (cur < s.length && s.charAt(cur) === ' ') cur += 1;
  return cur;
}

function classifyCatchAt(compact, idx) {
  const prev = idx > 0 ? compact.charAt(idx - 1) : '';
  const afterKw = idx + 5 < compact.length ? compact.charAt(idx + 5) : '';
  if (isIdentChar(prev) || isIdentChar(afterKw)) return null;
  let cur = skipSpaces(compact, idx + 5);
  if (compact.charAt(cur) === '(') {
    const close = compact.indexOf(')', cur + 1);
    if (close < 0) return null;
    cur = skipSpaces(compact, close + 1);
  }
  if (compact.charAt(cur) !== '{') return null;
  cur = skipSpaces(compact, cur + 1);
  if (cur === compact.length) return 'open';
  return compact.charAt(cur) === '}' ? 'inline' : null;
}

function hasCatchKind(compact, target) {
  let pos = 0;
  while (pos < compact.length) {
    const idx = compact.indexOf('catch', pos);
    if (idx < 0) return false;
    if (classifyCatchAt(compact, idx) === target) return true;
    pos = idx + 5;
  }
  return false;
}

function matchRustEmptyErr(compact, idx, target) {
  if (idx > 0 && WORD_CHAR.test(compact.charAt(idx - 1))) return { matched: false, next: idx + RUST_ERR_PREFIX.length };
  let cur = skipSpaces(compact, idx + RUST_ERR_PREFIX.length);
  if (compact.charAt(cur) !== '_') return { matched: false, next: idx + RUST_ERR_PREFIX.length };
  cur = skipSpaces(compact, cur + 1);
  if (!compact.startsWith(') = ', cur)) return { matched: false, next: cur };
  cur += 4;
  let end = cur;
  while (end < compact.length && compact.charAt(end) !== '{' && compact.charAt(end) !== ';') end += 1;
  if (end > cur && compact.charAt(end) === '{') {
    const after = skipSpaces(compact, end + 1);
    if (target === 'open' ? end === compact.length - 1 : compact.charAt(after) === '}') return { matched: true, next: end + 1 };
  }
  return { matched: false, next: end + 1 };
}

function hasRustEmptyErr(compact, target) {
  let pos = 0;
  while (pos < compact.length) {
    const idx = compact.indexOf(RUST_ERR_PREFIX, pos);
    if (idx < 0) return false;
    const step = matchRustEmptyErr(compact, idx, target);
    if (step.matched) return true;
    pos = step.next;
  }
  return false;
}

function isSwallowedInline(compact) {
  return hasCatchKind(compact, 'inline') || hasRustEmptyErr(compact, 'inline');
}

function isSwallowedOpen(compact) {
  return hasCatchKind(compact, 'open') || hasRustEmptyErr(compact, 'open');
}

function isTestFile(file) {
  const lower = String(file || '').toLowerCase();
  const parts = lower.split('/');
  for (let i = 0; i < parts.length - 1; i += 1) {
    if (TEST_DIRS.has(parts.at(i))) return true;
  }
  const base = parts.at(-1) || '';
  const dot = base.lastIndexOf('.');
  if (dot <= 0) return false;
  const stem = base.slice(0, dot);
  return stem.endsWith('.test') || stem.endsWith('_test') || stem.endsWith('.spec') || stem.endsWith('_spec');
}

function createState(record) {
  return {
    record,
    file: '',
    removedAssertions: 0,
    addedAssertions: 0,
    pyExcept: null,
    blockState: null,
    oldRem: 0,
    newRem: 0,
  };
}

function resetHunk(state) {
  if (state.removedAssertions > state.addedAssertions) {
    state.record(state.file, 'deleted-assertion');
  }
  state.removedAssertions = 0;
  state.addedAssertions = 0;
  state.pyExcept = null;
  state.blockState = null;
}

function tryHeaderLine(state, raw) {
  if (state.oldRem !== 0 || state.newRem !== 0) return false;
  if (raw.startsWith('diff --git ')) {
    resetHunk(state);
    state.file = '';
    return true;
  }
  if (raw.startsWith('+++ ')) {
    resetHunk(state);
    const target = decodeGitPath(raw.slice(4).trim()).replace(/^b\//, '');
    state.file = target === '/dev/null' ? '' : target;
    return true;
  }
  const hunk = parseHunkHeader(raw);
  if (hunk) {
    resetHunk(state);
    state.oldRem = hunk.oldRem;
    state.newRem = hunk.newRem;
    return true;
  }
  return raw.startsWith('--- ');
}

function updateBlockState(state, compact, isAdd) {
  if (state.blockState !== null && compact === '}') {
    if (state.blockState.touched || isAdd) {
      state.record(state.file, 'swallowed-error');
    }
    state.blockState = null;
  } else if (isSwallowedOpen(compact)) {
    state.blockState = { touched: isAdd };
  } else {
    state.blockState = null;
  }
}

function updatePyExcept(state, code, isAdd) {
  const indent = indentOf(code);
  if (state.pyExcept !== null && indent > state.pyExcept.indent) {
    if (isPyPass(code) && (isAdd || state.pyExcept.added)) {
      state.record(state.file, 'swallowed-error');
    }
    state.pyExcept = null;
  } else if (state.pyExcept !== null && indent <= state.pyExcept.indent) {
    state.pyExcept = null;
  }
  if (isPyExcept(code)) {
    state.pyExcept = { indent, added: isAdd };
  }
}

function processPostImageLine(state, raw) {
  const isAdd = raw.startsWith('+');
  if (isAdd) {
    if (state.newRem > 0) state.newRem -= 1;
  } else {
    if (state.oldRem > 0) state.oldRem -= 1;
    if (state.newRem > 0) state.newRem -= 1;
  }
  if (!state.file) return;

  const code = isAdd || raw.startsWith(' ') ? raw.slice(1) : raw;
  const compact = normalizeSpaces(code);
  if (COMMENT_LINE.test(code) || compact === '') {
    if (isAdd && state.blockState !== null) state.blockState.touched = true;
    return;
  }

  if (isAdd) {
    if (isTestFile(state.file) && ASSERT_LINE.test(compact)) {
      state.addedAssertions += 1;
    }
    if (SKIP_LINE.test(compact)) {
      state.record(state.file, 'skipped-test');
    }
    if (isSwallowedInline(compact) || isPyExceptInlinePass(code)) {
      state.record(state.file, 'swallowed-error');
    }
  }
  updateBlockState(state, compact, isAdd);
  updatePyExcept(state, code, isAdd);
}

// Scan a unified diff string and return one finding per (file, kind) trigger.
function scanDiff(diffText) {
  const findings = [];
  const seen = new Set();
  const state = createState((file, kind) => {
    const key = `${file}\0${kind}`;
    if (!seen.has(key)) {
      seen.add(key);
      findings.push({ file, kind });
    }
  });

  for (const raw of String(diffText || '').split(/\r?\n/)) {
    if (tryHeaderLine(state, raw) || raw.startsWith('\\')) continue;
    if (raw.startsWith('-')) {
      if (state.oldRem > 0) state.oldRem -= 1;
      if (state.blockState !== null) state.blockState.touched = true;
      const code = raw.slice(1);
      if (state.file && isTestFile(state.file) && !COMMENT_LINE.test(code) && ASSERT_LINE.test(normalizeSpaces(code))) {
        state.removedAssertions += 1;
      }
      continue;
    }
    processPostImageLine(state, raw);
  }

  resetHunk(state);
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
