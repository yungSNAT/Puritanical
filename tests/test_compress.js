#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Tool-output compressor tests — correctness guardrails and never-crash.
// Run: node --test tests/test_compress.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const {
  bigOutput, exists, listDir, makeTempDir, readText, remove, repoPath, under, writeText,
} = require('./helpers/sandbox');

const {
  extractText, rebuildResponse, scrub, compress, transform, limitsFor, toolAllowed, processPayload, THRESHOLDS,
  unsafeToolName, containsCredential, pruneSpill, clearSessionSpills, SPILL_MAX_AGE_MS, SPILL_MAX_BYTES,
} = require('../hooks/puritanical-compress-output');
const { handlePayload: handleSessionEnd } = require('../hooks/puritanical-session-end');
const { spawnSync } = require('node:child_process');

const FULL = THRESHOLDS;

// ── extractText ──────────────────────────────────────────────────────────────

test('extractText handles string, object, and array shapes', () => {
  assert.equal(extractText('plain'), 'plain');
  assert.equal(extractText({ stdout: 'out', stderr: 'err' }), 'out\nerr');
  assert.equal(extractText({ stdout: '', stderr: 'err' }), 'err');
  assert.equal(extractText({ stdout: '', stderr: '', extra: 'x'.repeat(20000) }), null);
  assert.equal(extractText([{ type: 'text', text: 'a' }, { type: 'text', text: 'b' }]), 'a\nb');
  assert.equal(extractText(null), null);
});

// ── compress ─────────────────────────────────────────────────────────────────

// The shipped Wasm through the hook: near the limit on each cut path, and
// real `rg --heading` output whose file names start with a number.
test('compress never returns a cut as long as its input', () => {
  const rg = ['rg-heading-numbered.txt', 'rg-heading-unsure.txt']
    .map((name) => readText(repoPath('tests', 'fixtures', name)));
  const inputs = [...rg];
  for (let over = 1; over <= 200; over++) {
    inputs.push(
      'line one\n'.repeat(19) + 'y'.repeat(over + 29),
      JSON.stringify(['x'.repeat(60), 'z'.repeat(over + 70), 'x'.repeat(60)]),
      'c'.repeat(200 + over),
    );
  }
  for (const text of inputs) {
    for (const maxChars of [20, 200]) {
      for (const headLines of [0, 3]) {
        for (const spill of [null, 's.txt']) {
          const out = compress(text, { maxChars, headLines, tailLines: 1 }, spill);
          assert.ok(out === null || out.length < text.length, `${text.slice(0, 20)} ${maxChars} ${headLines}`);
        }
      }
    }
  }
  const limits = { maxChars: 20, headLines: 0, tailLines: 1 };
  const numbered = compress(rg[0], limits, null);
  assert.ok(numbered.includes('first line of each group below, with a count of the rest'), numbered);
  assert.ok(numbered.includes('\n123-alpha\n1:TODO alpha task 1\n... +29 more\n'), numbered);
  const files = compress(rg[0].replace('123-alpha', 'src/alpha.rs').replace('45:beta', 'src/beta.rs'), limits, null);
  assert.ok(files.includes('first line of each file below, with a count of the rest'), files);
  assert.ok(files.includes('\nsrc/alpha.rs\n1:TODO alpha task 1\n... +29 more\n'), files);
});

test('compress identifies retained diff headers in the shipped Wasm', () => {
  const hunk = '@@ -1,40 +1,40 @@';
  const diff = '--- a/file\n+++ b/file\n' + hunk + '\n' + '-old line\n+new line\n'.repeat(40);
  const out = compress(diff, { maxChars: 200, headLines: 2, tailLines: 1 }, null);
  assert.ok(out.includes('1 diff header line(s) below'), out);
  assert.ok(out.includes('\n' + hunk + '\n'), out);
});

test('compress counts elided JSON items between the retained ends', () => {
  const items = Array.from({ length: 30 }, (_, i) => 'item ' + i);
  const out = compress(JSON.stringify(items), { maxChars: 100, headLines: 2, tailLines: 2 }, null);
  assert.deepEqual(JSON.parse(out), [
    ...items.slice(0, 3), '[puritanical: 24 items elided]', ...items.slice(-3),
  ]);
});

test('compress keeps head and tail, elides middle', () => {
  const text = bigOutput(500);
  const out = compress(text, FULL);
  assert.ok(out.length < text.length);
  assert.ok(out.startsWith('line 0 '));
  assert.ok(out.trimEnd().endsWith('x'.repeat(80)));
  assert.ok(out.includes('line 499 '));         // tail survived
  assert.ok(out.includes('[puritanical: elided'));      // marker present
  assert.ok(!out.includes('line 250 '));        // middle gone
});

test('compress salvages error lines from the elided middle', () => {
  const lines = bigOutput(500).split('\n');
  lines[250] = 'FATAL ERROR: connection refused at db.js:42';
  const out = compress(lines.join('\n'), FULL);
  assert.ok(out.includes('FATAL ERROR: connection refused at db.js:42'));
  assert.ok(out.includes('error-like line(s) below'));
});

test('compress marks the recovery limit and keeps the path to the original', () => {
  for (const count of [11, 12, 13]) {
    const lines = bigOutput(500).split('\n');
    for (let i = 0; i < count; i++) lines[200 + i] = 'error: item ' + i;
    const out = compress(lines.join('\n'), FULL, 'saved.log');
    assert.equal(out.includes('12 error-like lines (limit)'), count >= 12);
    assert.equal(out.includes('11 error-like line(s) below'), count === 11);
    assert.equal(out.match(/error: item /g).length, Math.min(count, 12));
    assert.ok(out.includes('Full output: saved.log'));
  }
});

test('compress hard-cuts a single giant line by chars', () => {
  const text = 'y'.repeat(50000);
  const out = compress(text, FULL);
  assert.ok(out.length < text.length);
  assert.ok(out.includes('elided'));
});

test('compress returns null when no win', () => {
  assert.equal(compress('short', FULL), null);
});

test('shared compressor never splits surrogate pairs at head/tail cuts', () => {
  const text = 'a'.repeat(3999) + '😀' + 'b'.repeat(5000) + '😀' + 'c'.repeat(3999);
  const out = compress(text, FULL);
  assert.ok(out.startsWith('a'.repeat(3999) + '\n'));
  assert.ok(out.endsWith('\n' + 'c'.repeat(3999)));
  assert.doesNotMatch(out, /[\uD800-\uDFFF]/u);
});

test('shared compressor windows long diagnostics around the match', () => {
  const lines = bigOutput(500).split('\n');
  lines[250] = '😀'.repeat(1000) + ' FATAL LATE_ERROR ' + '😀'.repeat(1000);
  const out = compress(lines.join('\n'), FULL);
  assert.match(out, /FATAL LATE_ERROR/);
  assert.doesNotMatch(out, /[\uD800-\uDFFF]/u);
});

// ── scrub (lossless tier) ────────────────────────────────────────────────────

test('scrub strips ANSI escapes', () => {
  const out = scrub('\x1b[31mFAIL\x1b[0m test_foo\n\x1b]0;title\x07plain');
  assert.equal(out, 'FAIL test_foo\nplain');
});

test('scrub collapses identical consecutive lines', () => {
  const out = scrub(Array(10).fill('WARN: retrying connection').join('\n'));
  assert.ok(out.includes('WARN: retrying connection'));
  assert.ok(out.includes('[puritanical: line repeated 10×]'));
  assert.equal(out.split('\n').length, 2);
});

test('scrub keeps short repeats and blank structure', () => {
  const src = 'a\na\na\n\nb';               // 3 repeats < threshold of 4
  assert.equal(scrub(src), src);
  assert.equal(scrub('x\n\n\n\n\ny'), 'x\n\ny');  // blank run → one blank
});

test('scrub collapses passing-test runs but keeps every failure', () => {
  const lines = [' FAIL  test/price.test.js'];
  for (let i = 0; i < 40; i++) lines.push(`    ✓ applyDiscount ${i * 100} at 10% → ${i * 90} (${i % 5} ms)`);
  lines.push('    ✕ applyDiscount rounds half-cents up: 1995 at 10% → 1796 (3 ms)');
  for (let i = 0; i < 40; i++) lines.push(`    ✓ slugs "Hello World ${i}" (2 ms)`);
  lines.push('Tests:       1 failed, 80 passed, 81 total');
  const out = scrub(lines.join('\n'));
  assert.ok(out.includes('FAIL  test/price.test.js'));
  assert.ok(out.includes('✕ applyDiscount rounds half-cents up'));
  assert.ok(out.includes('1 failed, 80 passed'));
  assert.ok(out.includes('[puritanical: 37 more passing/progress lines like these]'));
  assert.ok(out.split('\n').length < 15);
});

test('scrub leaves data rows that merely look alike untouched', () => {
  const csv = Array.from({ length: 50 }, (_, i) => `2024-01-${String(i % 28 + 1).padStart(2, '0')},cust${i},${i * 13}`).join('\n');
  assert.equal(scrub(csv), csv);
});

test('scrub minifies pretty JSON without touching strings or big integers', () => {
  const src = JSON.stringify([{ id: 'X', n: 1 }], null, 2).replace('"X"', '1234567890123456789').replace('"n"', '"a  b"');
  const out = scrub(src);
  assert.equal(out, '[{"id":1234567890123456789,"a  b":1}]');
  assert.equal(scrub('{ not json\n  at all }'), '{ not json\n  at all }');
});

test('transform scrubs medium outputs below the elision threshold', () => {
  const noisy = Array(50).fill('\x1b[32m✓\x1b[0m ok').join('\n') + '\n' + 'tail '.repeat(300);
  assert.ok(noisy.length < THRESHOLDS.maxChars);
  const out = transform(noisy, THRESHOLDS);
  assert.ok(out && out.length < noisy.length);
  assert.ok(!out.includes('\x1b['));
});

test('transform returns null when the win is trivial', () => {
  const clean = 'z'.repeat(2000);            // nothing to scrub, under maxChars
  assert.equal(transform(clean, THRESHOLDS), null);
});

test('transform still elides oversized outputs after scrubbing', () => {
  const out = transform(bigOutput(500), THRESHOLDS);
  assert.ok(out.includes('[puritanical: elided'));
});

// ── whole pipeline: command filter, then scrub ──────────────────────────────
const viaHook = (command, text) => transform(text, THRESHOLDS, undefined, undefined, command);

// A `git diff` whose hunk has 2 blank context lines in a row, in the form git
// prints them (one space, or nothing under diff.suppressBlankEmpty).
function blankContextPatch(blank) {
  const adds = Array.from({ length: 45 }, (_, i) => `+v${String(i).padStart(2, '0')} = ${'y'.repeat(30)}`);
  adds.push('+' + 'z'.repeat(46));
  const hunk = ['@@ -1,4 +1,50 @@', ' def a():', blank, blank, '-old', '+new', ...adds];
  const head = ['diff --git a/m.py b/m.py', 'index 1111111..2222222 100644', '--- a/m.py', '+++ b/m.py'];
  return { text: [...head, ...hunk].join('\n') + '\n', out: ['m.py', ...hunk].join('\n') };
}

test('a patch over the scrub threshold keeps its blank context lines', () => {
  for (const [blank, size] of [[' ', 1876], ['', 1874]]) {
    const { text, out } = blankContextPatch(blank);
    assert.equal(text.length, size);
    assert.equal(viaHook('git diff', text), out);
  }
});

test('an interrupted TAP block cannot hide the next failure', () => {
  const tap = 'ok 1 - first\n  ---\n  duration_ms: 1\nnot ok 2 - second\n  ---\n  message: bad result\n  ...\n';
  assert.equal(viaHook('npm test', tap), tap.slice(tap.indexOf('\n') + 1).trimEnd());
});

test('a TAP block at its test line depth and a run of skipped tests are kept', () => {
  const flat = 'ok 1 - first\n---\nduration_ms: 1\npanic: runtime error\n...\nnot ok 2 - second\n';
  assert.equal(viaHook('npm test', flat), flat.slice(flat.indexOf('\n') + 1).trimEnd());
  const skips = Array.from({ length: 40 }, (_, n) => `ok ${n + 1} - case ${n + 1} # SKIP needs a database`).join('\n');
  assert.equal(scrub(skips), skips);
  const todo = '\u2714 exports a ledger (0.08ms) # TODO';
  assert.equal(viaHook('npm test', `\u2714 parses config (0.08ms)\n${todo}\n`), todo);
});

test('patches retain combined hunks, carriage returns and final blank context', () => {
  const combined = '@@@@ -1,5 -1,5 -1,5 +1,5 @@@@\n' + '   unchanged\n'.repeat(5);
  assert.equal(scrub(combined), combined);
  for (const hunk of ['@@ -1 +1 @@\n-a\rb\n+c\rd\n', '@@ -1,3 +1,3 @@\n-old\n+new\n\n\n']) {
    const patch = 'diff --git a/a b/a\n--- a/a\n+++ b/a\n' + hunk;
    assert.equal(viaHook('git diff', patch) ?? patch, patch);
  }
});

test('a quote in a comment does not hide the next command from the filter', () => {
  const text = 'On branch main\nChanges not staged for commit:\n\tmodified:   x.js\nimport os\n\n\ndef f():\n\n\n    return 1\n';
  assert.equal(viaHook("git status # don't\ncat m.py # it's here", text), null);
});

test('git show leaves a file, a tree or a possible blob unfiltered', () => {
  const file = `commit ${'a'.repeat(40)}\nAuthor: x\n\ndiff --git a/x b/x\nindex 1111111..2222222 100644\n--- a/x\n+++ b/x\nplain line\n`;
  for (const command of ['git show 0123abc', 'git show HEAD^{tree}', 'git show $spec']) {
    assert.equal(viaHook(command, file), null, command);
  }
});

test('a test run that crashes keeps the crash output', () => {
  // `go test -v ./...` (go1.27.4) where `TestBoot` calls `log.Fatal`.
  const go = '=== RUN   TestOK\n--- PASS: TestOK (0.00s)\n=== RUN   TestBoot\n    app_test.go:11: starting\n'
    + '2026/12/06 21:53:43 open config.toml: no such file or directory\nFAIL\texample.com/m/app\t0.027s\n'
    + '=== RUN   TestOK\n    lib_test.go:5: fine\n--- PASS: TestOK (0.00s)\nPASS\nok  \texample.com/m/lib\t0.021s\nFAIL\n';
  const tap = 'TAP version 13\nok 1 - parses config\n  ---\n  duration_ms: 1.2\nnode:internal/process: uncaught Error: boom\n';
  for (const [command, text, kept] of [
    ['go test -v ./...', go, ['    app_test.go:11: starting', '2026/12/06 21:53:43 open config.toml: no such file or directory', 'FAIL\texample.com/m/app\t0.027s']],
    ['npm test', tap, ['node:internal/process: uncaught Error: boom']],
  ]) {
    const lines = (viaHook(command, text) ?? text).split('\n');
    for (const line of kept) assert.ok(lines.includes(line), `${command}: ${line}`);
  }
});

test('a chain of commands that each print is left unfiltered', () => {
  const commit = `commit ${'1'.repeat(40)}\nAuthor: Ada <ada@example.com>\nDate:   Sat Dec 6 10:00:00 2026 +1100\n\n    Fix the parser\n\n`
    + ['one', 'two', 'three', 'four', 'five'].map(w => `    Body line ${w}.`).join('\n') + '\n';
  const go = '=== RUN   TestBoot\n2026/12/06 10:00:00 open config.toml: no such file or directory\nFAIL\texample.com/app\t0.012s\n';
  const cargo = 'running 1 test\ntest tests::b ... FAILED\n\nfailures:\n\n---- tests::b stdout ----\nboom\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n';
  assert.equal(viaHook('git log -1 && git show HEAD', commit + commit), null);
  assert.equal(viaHook('go test -v ./... ; cargo test', go + cargo), null);
});

// ── dedup ────────────────────────────────────────────────────────────────────

test('identical consecutive tool output becomes a marker (isolated config dir)', () => {
  const dir = require('fs').mkdtempSync(require('path').join(require('os').tmpdir(), 'puritanical-dedup-'));
  const saved = process.env.CLAUDE_CONFIG_DIR;
  process.env.CLAUDE_CONFIG_DIR = dir;
  try {
    const payload = { tool_name: 'Bash', session_id: 'sess-1', tool_response: 'FAIL test_x\n' + 'ctx '.repeat(1000) };
    const first = processPayload(payload, 'on');
    const second = processPayload(payload, 'on');
    assert.ok(second && second.includes('byte-identical to the previous Bash result'));
    assert.ok(second.includes('FAIL test_x'));          // first lines kept
    assert.notDeepEqual(first, second);                  // only the repeat is deduped
    const third = processPayload({ tool_name: 'Bash', session_id: 'sess-1', tool_response: 'different '.repeat(300) }, 'on');
    assert.ok(third == null || !third.includes('byte-identical'));
    // New session must NOT dedup against the old one — the earlier copy is
    // not in the new session's context.
    const newSession = processPayload({ ...payload, session_id: 'sess-2' }, 'on');
    assert.ok(newSession == null || !newSession.includes('byte-identical'));
    // No session_id (portability unknowns) → dedup skipped entirely.
    const noSess = processPayload({ tool_name: 'Bash', tool_response: payload.tool_response }, 'on');
    assert.ok(noSess == null || !noSess.includes('byte-identical'));
  } finally {
    if (saved !== undefined) process.env.CLAUDE_CONFIG_DIR = saved;
    else delete process.env.CLAUDE_CONFIG_DIR;
    require('fs').rmSync(dir, { recursive: true, force: true });
  }
});

test('REGRESSION: two hook copies on ONE tool call must not dedup each other', () => {
  const dir = require('fs').mkdtempSync(require('path').join(require('os').tmpdir(), 'puritanical-dupreg-'));
  const saved = process.env.CLAUDE_CONFIG_DIR;
  process.env.CLAUDE_CONFIG_DIR = dir;
  try {
    const call = {
      tool_name: 'Bash', session_id: 'sess-1', tool_use_id: 'toolu_01AAA',
      tool_response: 'line one never seen before\n' + 'payload '.repeat(400),
    };
    const copyA = processPayload(call, 'on');   // plugin-manifest registration
    const copyB = processPayload(call, 'on');   // settings.json registration
    assert.ok(copyA == null || !copyA.includes('byte-identical'));
    assert.ok(copyB == null || !copyB.includes('byte-identical'),
      'second registration falsely deduped a first-seen output');

    // A genuine re-run of the same command is a different tool call, so the
    // real dedup must still fire.
    const rerun = processPayload({ ...call, tool_use_id: 'toolu_02BBB' }, 'on');
    assert.ok(rerun && rerun.includes('byte-identical to the previous Bash result'));
  } finally {
    if (saved !== undefined) process.env.CLAUDE_CONFIG_DIR = saved;
    else delete process.env.CLAUDE_CONFIG_DIR;
    require('fs').rmSync(dir, { recursive: true, force: true });
  }
});

// ── limitsFor ────────────────────────────────────────────────────────────────

test('one threshold set, no levels', () => {
  assert.equal(limitsFor().maxChars, THRESHOLDS.maxChars);
  assert.equal(limitsFor().headLines, THRESHOLDS.headLines);
  assert.equal(limitsFor().tailLines, THRESHOLDS.tailLines);
});

test('env vars override thresholds', () => {
  process.env.PURITANICAL_COMPRESS_MAX_CHARS = '1234';
  assert.equal(limitsFor().maxChars, 1234);
  delete process.env.PURITANICAL_COMPRESS_MAX_CHARS;
});

// ── toolAllowed — the correctness allowlist ──────────────────────────────────

test('Read/Edit/Write are NEVER compressed (Edit old_string correctness)', () => {
  assert.equal(toolAllowed('Read'), false);
  assert.equal(toolAllowed('Edit'), false);
  assert.equal(toolAllowed('Write'), false);
  assert.equal(toolAllowed('NotebookEdit'), false);
});

test('Bash, Agent, mcp__ tools are compressible', () => {
  assert.equal(toolAllowed('Bash'), true);
  assert.equal(toolAllowed('Agent'), true);
  assert.equal(toolAllowed('mcp__context7__query-docs'), true);
  assert.equal(toolAllowed('mcp__github__list_issues'), true);
});

// File readers, LSP tools and code-host file tools return content the model
// quotes back or edits against, so the shared name guard keeps them whole,
// even when PURITANICAL_COMPRESS_TOOLS names them.
const UNSAFE_MCP = [
  'mcp__tokensave__tokensave_read', 'mcp__filesystem__read_text_file', 'mcp__github__get_file_contents',
  'mcp__github__search_code', 'mcp__ide__lsp_hover', 'mcp__serena__find_symbol', 'mcp__lsp__goto_definition',
  'mcp__gitlab__get_blob', 'mcp__repo__view_source', 'mcp__x__apply_patch', 'mcp__ide__hover',
  'mcp__ide__find_references', 'mcp__lsp__goto_implementation', 'mcp__lsp__goto_declaration',
];

test('MCP file, source and LSP tools are never compressed (Claude/Pi)', () => {
  for (const t of UNSAFE_MCP) assert.equal(toolAllowed(t), false, t);
  process.env.PURITANICAL_COMPRESS_TOOLS = UNSAFE_MCP.join(',');
  try {
    for (const t of UNSAFE_MCP) assert.equal(toolAllowed(t), false, `${t} via override`);
  } finally { delete process.env.PURITANICAL_COMPRESS_TOOLS; }
});

test('unsafeToolName is the one guard the proxy, Pi, Copilot and OpenCode share', () => {
  const { mcpToolAllowed } = require('../hooks/puritanical-mcp-proxy');
  const { piToolAllowed } = require('../pi-extension/index.js');
  const { copilotToolAllowed, opencodeToolAllowed } = require('../hooks/puritanical-compress-output');
  for (const t of ['get_file_contents', 'search_code', 'lsp_references', 'find_symbol', 'read_resource', 'hover',
    'find_references', 'goto_implementation']) {
    assert.equal(unsafeToolName(t), true, t);
    assert.equal(mcpToolAllowed(t), false, `proxy: ${t}`);
  }
  assert.equal(mcpToolAllowed('run_logs'), true);
  assert.equal(piToolAllowed('mcp__github__get_file_contents'), false);
  assert.equal(piToolAllowed('mcp__github__list_issues'), true);
  process.env.PURITANICAL_COMPRESS_TOOLS = 'bash,github_get_file_contents,github-tools_search_code';
  try {
    assert.equal(copilotToolAllowed('github_get_file_contents'), false);
    assert.equal(opencodeToolAllowed('github-tools_search_code'), false);
    assert.equal(opencodeToolAllowed('bash'), true);
  } finally { delete process.env.PURITANICAL_COMPRESS_TOOLS; }
  for (const t of ['Bash', 'Agent', 'WebFetch', 'WebSearch', 'Grep', 'Glob', 'powershell', 'web_fetch', 'task', 'shell', 'list']) {
    assert.equal(unsafeToolName(t), false, `built-in ${t} must stay compressible`);
  }
});

test('PURITANICAL_COMPRESS_TOOLS overrides the allowlist', () => {
  process.env.PURITANICAL_COMPRESS_TOOLS = 'Grep';
  assert.equal(toolAllowed('Bash'), false);
  assert.equal(toolAllowed('Grep'), true);
  assert.equal(toolAllowed('mcp__x__y'), false); // override disables mcp__ default
  delete process.env.PURITANICAL_COMPRESS_TOOLS;
});

// ── processPayload — full pipeline ───────────────────────────────────────────

test('processPayload compresses a big Bash output', () => {
  const out = processPayload({ tool_name: 'Bash', tool_response: { stdout: bigOutput(500) } }, 'on');
  assert.ok(out && out.includes('[puritanical: elided'));
});

test('processPayload passes small outputs through (null)', () => {
  assert.equal(processPayload({ tool_name: 'Bash', tool_response: 'tiny' }, 'on'), null);
});

test('processPayload does nothing when mode is off or missing', () => {
  const payload = { tool_name: 'Bash', tool_response: bigOutput(500) };
  assert.equal(processPayload(payload, 'off'), null);
  assert.equal(processPayload(payload, null), null);
});

test('PURITANICAL_COMPRESS=0 is a kill switch', () => {
  process.env.PURITANICAL_COMPRESS = '0';
  assert.equal(processPayload({ tool_name: 'Bash', tool_response: bigOutput(500) }, 'on'), null);
  delete process.env.PURITANICAL_COMPRESS;
});

test('processPayload never throws on garbage', () => {
  assert.equal(processPayload(null, 'on'), null);
  assert.equal(processPayload({}, 'on'), null);
  assert.equal(processPayload({ tool_name: 'Bash' }, 'on'), null);
  assert.equal(processPayload({ tool_name: 'Bash', tool_response: 12345 }, 'on'), null);
});

// ── rebuildResponse: the replacement must match the tool's output shape ──────
// Regression guard for #3 (@sovdchains): emitting a bare string for an
// object-shaped tool made Claude Code reject every replacement, so the
// compressor silently did nothing while still logging savings.

test('REGRESSION #3: object-shaped response stays an object', () => {
  const res = { stdout: 'original', stderr: '', interrupted: false };
  const out = rebuildResponse(res, 'compressed');
  assert.equal(typeof out, 'object');
  assert.equal(out.stdout, 'compressed');
  // untouched fields survive, or the harness rejects on the schema again
  assert.equal(out.interrupted, false);
});

test('REGRESSION #3: stderr is blanked so it is not duplicated', () => {
  // extractText folds stderr into the compressed text; leaving it would repeat it
  const out = rebuildResponse({ stdout: 'a', stderr: 'boom' }, 'a\nboom');
  assert.equal(out.stdout, 'a\nboom');
  assert.equal(out.stderr, '');
  const stderrOnly = rebuildResponse({ stdout: '', stderr: 'boom' }, 'boom');
  assert.equal(stderrOnly.stdout, 'boom');
  assert.equal(stderrOnly.stderr, '');
});

test('string-shaped response stays a string', () => {
  assert.equal(rebuildResponse('original', 'compressed'), 'compressed');
  assert.equal(rebuildResponse(null, 'compressed'), 'compressed');
});

test('alternative string carriers are found', () => {
  assert.equal(rebuildResponse({ output: 'x' }, 'c').output, 'c');
  assert.equal(rebuildResponse({ result: 'x' }, 'c').result, 'c');
  assert.equal(rebuildResponse({ text: 'x' }, 'c').text, 'c');
});

test('unknown shapes are skipped, never guessed', () => {
  // a wrong guess is silently rejected by the harness — the bug we are fixing
  assert.equal(rebuildResponse([{ type: 'text', text: 'x' }], 'c'), null);
  assert.equal(rebuildResponse({ content: [{ text: 'x' }] }, 'c'), null);
  assert.equal(rebuildResponse({ nothing: 1 }, 'c'), null);
  const emptyWithExtra = { stdout: '', stderr: '', extra: 'x'.repeat(20000) };
  assert.equal(rebuildResponse(emptyWithExtra, 'c'), null);
  assert.equal(processPayload({ tool_name: 'Bash', tool_response: emptyWithExtra }, 'on'), null);
});

// ── recoverable elision (spill) ─────────────────────────────────────────────
// Destroying the middle made re-running the command the only way to get it
// back: more expensive than the elision saved, and wrong for anything
// non-idempotent. These cover the escape hatch that replaced that.

const fs = require('fs');

function withSpillDir(fn) {
  const dir = makeTempDir('puritanical-spill-test-');
  const prev = process.env.CLAUDE_CONFIG_DIR;
  process.env.CLAUDE_CONFIG_DIR = dir;
  try { return fn(dir); }
  finally {
    if (prev === undefined) delete process.env.CLAUDE_CONFIG_DIR;
    else process.env.CLAUDE_CONFIG_DIR = prev;
    remove(dir, { recursive: true, force: true });
  }
}

test('another agent or a partial result cannot stand in for an earlier response', () => {
  withSpillDir(() => {
    const text = 'line one\n' + 'item '.repeat(600);
    const payload = { tool_name: 'Bash', session_id: 'shared', tool_response: text };
    const run = extra => processPayload({ ...payload, ...extra }, 'on');
    assert.equal(run({ agent_id: 'a' }), null);
    assert.equal(run({ agent_id: 'b' }), null);
    assert.equal(run({}), null);
    assert.equal(run({ agent_id: 'a' }), null);
    assert.equal(run({ tool_response: { stdout: text, truncated: true } }), null);
    assert.equal(run({ tool_response: { stderr: text, stdout: '' } }), null);
    assert.equal(run({ truncated: true }), null);
    assert.equal(run({ stashed: true }), null);
    assert.equal(run({ persistedOutputPath: 'saved.log' }), null);
    assert.match(run({}), /byte-identical/);
  });
});

test('a large or partial result in between ends a repeat', () => {
  withSpillDir(() => {
    const text = 'line one\n' + 'item '.repeat(600);
    const payload = { tool_name: 'Bash', session_id: 'between', tool_response: text };
    const run = extra => processPayload({ ...payload, ...extra }, 'on');
    for (const between of [
      { tool_response: 'data '.repeat(4000) },
      { tool_response: { stdout: 'other '.repeat(600), stderr: '' } },
      { tool_response: 'other '.repeat(600), truncated: true },
    ]) {
      assert.equal(run({}), null);
      run(between);
      assert.equal(run({}), null);
      assert.match(run({}), /byte-identical/);
      // A subagent's result is not in this context.
      run({ ...between, agent_id: 'worker' });
      assert.match(run({}), /byte-identical/);
      run({ tool_response: 'reset '.repeat(600) });
    }
  });
});

test('a new context cannot reuse the previous duplicate marker', () => {
  withSpillDir(dir => {
    const payload = { tool_name: 'Bash', session_id: 'shared', tool_response: 'item '.repeat(600) };
    const run = () => processPayload(payload, 'on');
    for (const source of ['compact', 'resume', 'clear']) {
      assert.equal(run(), null);
      assert.match(run(), /byte-identical/);
      require('node:child_process').execFileSync(process.execPath, [repoPath('hooks', 'puritanical-activate.js')], {
        env: { HOME: dir, USERPROFILE: dir, CLAUDE_CONFIG_DIR: dir, PURITANICAL_HOME: dir,
          PURITANICAL_UPDATE_CHECK: '0', SystemRoot: process.env.SystemRoot },
        input: JSON.stringify({ source }), timeout: 5000,
      });
    }
    assert.equal(run(), null);
  });
});

test('a repeated cut keeps its recovery path', () => {
  withSpillDir(() => {
    for (const tool_response of ['data '.repeat(6000), bigOutput(500)]) {
      const payload = { tool_name: 'Bash', session_id: 'repeat-cut', tool_response };
      for (const tool_use_id of ['first', 'second']) {
        const out = processPayload({ ...payload, tool_use_id }, 'on');
        assert.match(out, /Full output: /);
        assert.doesNotMatch(out, /byte-identical/);
      }
    }
  });
});

test('an elided output spills in full and the marker points at it', () => {
  withSpillDir(() => {
    const text = bigOutput(500);
    const out = transform(text, FULL, 'Bash');

    const marker = out.split('\n').find(l => l.includes('puritanical:'));
    const m = marker.match(/Full output: (\S+)/);
    assert.ok(m, `marker carries no path: ${marker}`);

    const spilled = readText(m[1]);
    assert.equal(spilled, text, 'spill is not the complete output');
    assert.ok(out.length < text.length, 'compression did not shrink');

    // the point of the exercise: a line from the destroyed middle is recoverable
    assert.ok(!out.includes('line 250 '), 'middle was not actually elided');
    assert.ok(spilled.includes('line 250 '), 'middle is not recoverable');

    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Inspects a file this test created under os.tmpdir().
    if (process.platform !== 'win32') assert.equal(fs.statSync(m[1]).mode & 0o777, 0o600, 'spill is not owner-only'); // NTFS has no POSIX mode bits // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  });
});

test('spilling is off for callers that pass no tool name', () => {
  withSpillDir((dir) => {
    const out = transform(bigOutput(500), FULL);
    assert.doesNotMatch(out, /Full output:/);
    assert.ok(!exists(under(dir, 'puritanical-spill')), 'replay path wrote spill files');
  });
});

test('PURITANICAL_COMPRESS_SPILL=0 elides without the escape hatch', () => {
  withSpillDir((dir) => {
    process.env.PURITANICAL_COMPRESS_SPILL = '0';
    try {
      const out = transform(bigOutput(500), FULL, 'Bash');
      assert.ok(out.length < bigOutput(500).length, 'still must compress');
      assert.doesNotMatch(out, /Full output:/);
      assert.ok(!exists(under(dir, 'puritanical-spill')));
    } finally { delete process.env.PURITANICAL_COMPRESS_SPILL; }
  });
});

test('the spill directory stays bounded', () => {
  withSpillDir((dir) => {
    for (let i = 0; i < 55; i++) transform(bigOutput(500, `run${i}`), FULL, 'Bash');
    const files = listDir(under(dir, 'puritanical-spill'));
    assert.ok(files.length <= 41, `spill dir grew to ${files.length} files`);
  });
});

// Spill files outlive the session, so output carrying a credential is elided
// without being written to disk. Fixtures are assembled at run time so the
// source holds no credential-shaped literal for scanners to flag.
const CREDENTIALS = {
  'PEM private key': '-----BEGIN RSA ' + 'PRIVATE KEY-----\nMIIEow' + 'A'.repeat(40),
  'OpenSSH private key': '-----BEGIN OPENSSH ' + 'PRIVATE KEY-----',
  JWT: 'ey' + 'JhbGciOiJIUzI1NiJ9.' + 'ey' + 'JzdWIiOiIxMjM0NTY3ODkwIn0.' + 'S'.repeat(43),
  'AWS access key ID': 'AK' + 'IA' + 'Q'.repeat(16),
  'AWS secret key': 'aws_secret_access_key = ' + 'a/B+'.repeat(10),
  'GCP API key': 'AI' + 'za' + 'S'.repeat(35),
  'GCP OAuth token': 'ya' + '29.' + 'a0'.repeat(20),
  'GCP client secret': 'GOC' + 'SPX-' + 'x'.repeat(28),
  'Azure storage key': 'DefaultEndpointsProtocol=https;Account' + 'Key=' + 'Ab+/'.repeat(10),
  'Azure SAS signature': 'https://a.blob.core.windows.net/c?sv=2024&' + 'sig=' + 'AbC%2B'.repeat(6),
  'Azure client secret': 'abc' + '8Q~' + 'd'.repeat(34),
  'GitHub classic token': 'gh' + 'p_' + 'A1'.repeat(18),
  'GitHub OAuth token': 'gh' + 'o_' + 'B2'.repeat(18),
  'GitHub fine-grained token': 'github' + '_pat_' + '11ABC'.repeat(6),
  'Authorization header': 'Authorization: ' + 'Bearer ' + 'tok.en-' + 'z'.repeat(20),
  'JSON Authorization header': '{"authorization": "' + 'Basic ' + 'dXNlcjpwYXNz"}',
  'OAuth 1.0 Authorization header': 'Authorization: ' + 'OAuth oauth_consumer_key="k", oauth_signature="s"',
  'bare Authorization token': 'authorization=' + 'Zx9'.repeat(8),
  'realm-first OAuth header': 'Authorization: OAuth realm="r", ' + 'oauth_consumer_key="k", oauth_signature="s"',
  'lowercase opaque Bearer token': 'Authorization: Bearer ' + 'qwertyuiop'.repeat(3),
  'mixed-case header name': 'aUtHoRiZaTiOn: Bearer ' + 'tok3n'.repeat(4),
  'hyphen-prefixed JWT': 'session-' + 'ey' + 'JhbGciOiJIUzI1NiJ9.' + 'ey' + 'JzdWIiOiIxMjM0NTY3ODkwIn0.' + 'S'.repeat(43),
  'hyphen-prefixed GCP client secret': 'client-GOC' + 'SPX-' + 'x'.repeat(28),
};

test('containsCredential detects each credential pattern', () => {
  for (const [name, secret] of Object.entries(CREDENTIALS)) {
    assert.equal(containsCredential(`noise before ${secret} noise after`), true, name);
  }
  for (const clean of ['line 1 ok', 'Authorization: required', 'Authorization: required for all endpoints',
    'Authorization: token required', 'authorization: Bearer required', 'Authorization: required for internationalization',
    'eyJ short', 'eyJabc.def.ghi',
    'ghp_ short', 'see the private key docs']) {
    assert.equal(containsCredential(clean), false, clean);
  }
});

// '-' is a \b boundary, so a \b-anchored JWT pattern took over 100 s on this.
test('containsCredential stays linear on adversarial runs', () => {
  for (const unit of ['eyJ-', '-eyJabcdefghijkl', 'eyJabcdefghijk.x', 'GOCSPX-', 'ya29.', 'github_pat_', 'abc1Q~',
    'authorization:', 'Authorization: token ', 'authorization:abcdefgh']) {
    const started = Date.now();
    containsCredential(unit.repeat(50000));
    assert.ok(Date.now() - started < 5000, `${unit} took ${Date.now() - started} ms`);
  }
});

test('output carrying a credential is elided but never spilled', () => {
  for (const [name, secret] of Object.entries(CREDENTIALS)) {
    withSpillDir((dir) => {
      const lines = bigOutput(500).split('\n');
      lines[250] = secret;
      const text = lines.join('\n');
      const out = transform(text, FULL, 'Bash');
      assert.ok(out && out.length < text.length, `${name}: still must compress`);
      assert.doesNotMatch(out, /Full output:/, name);
      assert.ok(!exists(under(dir, 'puritanical-spill')), `${name}: spilled to disk`);
    });
  }
});

test('clean output that only mentions credentials still spills', () => {
  withSpillDir((dir) => {
    const text = bigOutput(500) + '\nAuthorization: required\nAuthorization: token required\nprivate key rotation docs';
    const out = transform(text, FULL, 'Bash');
    const m = out.match(/Full output: (\S+)/);
    assert.ok(m, 'clean output lost its spill');
    assert.equal(readText(m[1]), text);
    assert.equal(listDir(under(dir, 'puritanical-spill')).length, 1);
  });
});

test('a broken spill target still compresses', () => {
  withSpillDir((dir) => {
    // a file where the directory should be: mkdir fails, elision must not
    writeText(under(dir, 'puritanical-spill'), 'not a directory');
    const text = bigOutput(500);
    const out = transform(text, FULL, 'Bash');
    assert.ok(out && out.length < text.length, 'a failed spill broke compression');
    assert.doesNotMatch(out, /Full output:/);
  });
});

// PURITANICAL_COMPRESS_TOOLS overrides the allowlist; it must not be able to switch
// off the Read/Edit/Write exclusion. That exclusion is the one thing standing
// between the compressor and a corrupted edit: Read output feeds Edit's
// old_string, so eliding it makes the model edit text it never saw. The Pi
// extension (NEVER_COMPRESS) and the OpenCode path (UNSAFE_TOOLS_OPENCODE)
// always enforced this; the Claude and Copilot paths used to let the env var
// through.
test('PURITANICAL_COMPRESS_TOOLS cannot re-enable Read/Edit/Write (Claude)', () => {
  const saved = process.env.PURITANICAL_COMPRESS_TOOLS;
  process.env.PURITANICAL_COMPRESS_TOOLS = 'Bash,Read,Edit,Write,NotebookEdit';
  try {
    for (const t of ['Read', 'Edit', 'Write', 'NotebookEdit']) {
      assert.equal(toolAllowed(t), false, `${t} must stay excluded`);
    }
    assert.equal(toolAllowed('Bash'), true, 'the override itself must still work');
  } finally {
    if (saved !== undefined) process.env.PURITANICAL_COMPRESS_TOOLS = saved;
    else delete process.env.PURITANICAL_COMPRESS_TOOLS;
  }
});

test('the exclusion is case-insensitive and survives an empty override', () => {
  const saved = process.env.PURITANICAL_COMPRESS_TOOLS;
  try {
    delete process.env.PURITANICAL_COMPRESS_TOOLS;
    for (const t of ['read', 'READ', 'ReAd', 'write', 'edit']) {
      assert.equal(toolAllowed(t), false, `${t} must stay excluded`);
    }
    // defaults still intact
    assert.equal(toolAllowed('Bash'), true);
    assert.equal(toolAllowed('mcp__server__tool'), true);
  } finally {
    if (saved !== undefined) process.env.PURITANICAL_COMPRESS_TOOLS = saved;
  }
});

test('pruneSpill bounds spills by age and total byte size whilst retaining keep', () => {
  withSpillDir((dir) => {
    const out1 = transform(bigOutput(500, 'age-old'), FULL, 'Bash', dir, undefined, 'sess-old');
    const out2 = transform(bigOutput(500, 'age-new'), FULL, 'Bash', dir, undefined, 'sess-new');
    const f1 = out1.match(/Full output: (\S+)/)[1];
    const f2 = out2.match(/Full output: (\S+)/)[1];
    const sDir = under(dir, 'puritanical-spill');
    const now = Date.now();
    // Age-expire f1 whilst keeping f2 fresh.
    const fs = require('node:fs');
    const oldSec = (now - SPILL_MAX_AGE_MS - 60_000) / 1000;
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Isolated temp spill file in unit test.
    fs.utimesSync(f1, oldSec, oldSec); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    pruneSpill(sDir, { now, maxAgeMs: SPILL_MAX_AGE_MS, maxBytes: SPILL_MAX_BYTES });
    assert.equal(exists(f1), false, 'expired spill must be removed');
    assert.equal(exists(f2), true, 'fresh spill must remain');

    // Corrupt, non-array and path-traversal session index files are ignored safely.
    writeText(under(sDir, '.session-000000000001.json'), '{not json');
    writeText(under(sDir, '.session-000000000002.json'), '{"not":"array"}');
    writeText(under(sDir, '.session-000000000003.json'), JSON.stringify(['../escape.txt', 'bad']));
    pruneSpill(sDir, { now: Date.now(), maxAgeMs: SPILL_MAX_AGE_MS, maxBytes: SPILL_MAX_BYTES });
    assert.equal(exists(under(sDir, '.session-000000000001.json')), false);
    assert.equal(exists(under(sDir, '.session-000000000002.json')), false);
    assert.equal(exists(under(sDir, '.session-000000000003.json')), false);

    // Byte budget evicts older files even when count < 40, whilst always keeping `keep`.
    const out3 = transform(bigOutput(500, 'size-keep'), FULL, 'Bash', dir);
    const f3 = out3.match(/Full output: (\S+)/)[1];
    const keepName = require('node:path').basename(f3);
    pruneSpill(sDir, { keep: keepName, now: Date.now(), maxBytes: 100 });
    assert.equal(exists(f3), true, 'just-written keep file must survive even over byte cap');
    assert.equal(exists(f2), false, 'older spill over byte cap must be evicted');
  });
});

test('clearSessionSpills deletes exclusive session spills, keeps shared spills and runs via SessionEnd hook', () => {
  withSpillDir((dir) => {
    // Missing spill directory is a quiet no-op and must not create the directory.
    clearSessionSpills(dir, 'never-spilled');
    assert.equal(exists(under(dir, 'puritanical-spill')), false);

    const exclusiveText = bigOutput(500, 'only-session-a');
    const sharedText = bigOutput(500, 'shared-by-a-and-b');
    const otherText = bigOutput(500, 'only-session-b');
    const fExcl = transform(exclusiveText, FULL, 'Bash', dir, undefined, 'sess-a').match(/Full output: (\S+)/)[1];
    const fShared = transform(sharedText, FULL, 'Bash', dir, undefined, 'sess-a').match(/Full output: (\S+)/)[1];
    transform(sharedText, FULL, 'Bash', dir, undefined, 'sess-b');
    const fOther = transform(otherText, FULL, 'Bash', dir, undefined, 'sess-b').match(/Full output: (\S+)/)[1];

    handleSessionEnd('\uFEFF' + JSON.stringify({ session_id: 'sess-a' }), dir);
    assert.equal(exists(fExcl), false, 'exclusive spill of ended session must be deleted');
    assert.equal(exists(fShared), true, 'shared spill still owned by live session must stay');
    assert.equal(exists(fOther), true, 'other live session spill must stay');

    // Also test CLI entrypoint (and invalid JSON fallback) via subprocess.
    const hookScript = repoPath('hooks', 'puritanical-session-end.js');
    const res = spawnSync(process.execPath, [hookScript], {
      input: JSON.stringify({ session_id: 'sess-b' }),
      encoding: 'utf8',
      env: { ...process.env, CLAUDE_CONFIG_DIR: dir },
      timeout: 10000,
    });
    assert.equal(res.status, 0);
    assert.equal(exists(fShared), false, 'shared spill deleted once last owner ends');
    assert.equal(exists(fOther), false, 'sess-b spill deleted on SessionEnd');

    handleSessionEnd('not json', dir);
  });
});
