#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Differential parity test: compares the native Rust `puritanical-tools hook`
// subcommands byte-for-byte against the reference Node hooks across payloads,
// env precedence, state files, exit codes and error paths.
// Run: PURITANICAL_TOOLS_BIN=tools/target/release/puritanical-tools node --test tests/test_hooks_rust_parity.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const {
  bigOutput, exists, listDir, makeDir, readJson, readText, repoPath, tempRoot, under, writeText,
} = require('./helpers/sandbox');

const NODE_COMPRESS = repoPath('hooks', 'puritanical-compress-output.js');
const NODE_RUN = repoPath('hooks', 'puritanical-run.js');

function findRustBin() {
  const explicit = process.env.PURITANICAL_TOOLS_BIN;
  if (explicit) {
    assert.ok(exists(explicit), `PURITANICAL_TOOLS_BIN not found: ${explicit}`);
    return explicit;
  }
  const exe = process.platform === 'win32' ? 'puritanical-tools.exe' : 'puritanical-tools';
  for (const candidate of [
    repoPath('tools', 'target', 'release', exe),
    repoPath('tools', 'target', 'debug', exe),
  ]) {
    if (exists(candidate)) return candidate;
  }
  return null;
}

const RUST_BIN = findRustBin();

function baseEnv(root, extra = {}) {
  const inherited = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !/^(?:PURITANICAL|CHISLE)_/i.test(k)),
  );
  return {
    ...inherited,
    HOME: root,
    USERPROFILE: root,
    CLAUDE_CONFIG_DIR: under(root, 'claude'),
    COPILOT_HOME: under(root, 'copilot'),
    XDG_CONFIG_HOME: under(root, 'xdg'),
    PURITANICAL_DEFAULT_MODE: 'on',
    PURITANICAL_COMPRESS_MAX_CHARS: '8000',
    ...extra,
  };
}

function invoke(cmd, args, input, env) {
  const res = spawnSync(cmd, args, { // NOSONAR -- parity harness invokes fixed repo hook script and compiled puritanical-tools binary in isolated temp directories
    input,
    encoding: 'utf8',
    env,
    timeout: 15000,
  });
  return {
    status: res.status === null ? 1 : res.status,
    stdout: res.stdout || '',
    stderr: res.stderr || '',
  };
}

function normalizeRoot(text, root) {
  const escaped = JSON.stringify(root).slice(1, -1);
  return text.split(escaped).join('<ROOT>').split(root).join('<ROOT>');
}

function setupClaude(root, mode = 'on') {
  const dir = under(root, 'claude');
  makeDir(dir, { recursive: true });
  if (mode !== null) writeText(under(dir, '.puritanical-active'), mode);
}

test('parity: compress-output matches Node byte-for-byte across Claude, Copilot, dedup, spill and filters', { skip: !RUST_BIN }, (t) => {
  const big = bigOutput(400);
  const ansi = Array(50).fill('\x1b[32m✓\x1b[0m ok').join('\n') + '\n' + 'tail '.repeat(300);
  const gitStatus = [
    'On branch main',
    'Your branch is up to date with \'origin/main\'.',
    '',
    'Changes not staged for commit:',
    '  (use "git add <file>..." to update what will be committed)',
    '  (use "git restore <file>..." to discard changes in working directory)',
    '\tmodified:   src/app.js',
    '',
    'no changes added to commit (use "git add" and/or "git commit -a")',
  ].join('\n');
  const surrogate = 'a'.repeat(3999) + '😀' + 'b'.repeat(5000) + '😀' + 'c'.repeat(3999);
  const credential = `${big}\n${'AK' + 'IA' + 'Q'.repeat(16)}\n`;
  const lonePayload = `{"tool_name":"Bash","meta":"\\ud800","tool_response":"\\ud800${'a'.repeat(5000)}\\n${'b'.repeat(5000)}"}`;

  const cases = [
    ['claude bash elide + spill + stats', { tool_name: 'Bash', tool_input: { command: 'echo hi' }, tool_response: { stdout: big, stderr: '' }, session_id: 's1', tool_use_id: 't1' }, {}],
    ['claude bash string response + BOM', { tool_name: 'Bash', tool_response: ansi, session_id: 's2' }, {}, true],
    ['claude command filter (git status)', { tool_name: 'Bash', tool_input: { command: 'git status' }, tool_response: { stdout: gitStatus, stderr: '' } }, {}],
    ['claude powershell unsafe command skips filter', { tool_name: 'PowerShell', tool_input: { command: 'git status | Select-Object' }, tool_response: { stdout: gitStatus, stderr: '' } }, {}],
    ['claude powershell >||& operator skips filter', { tool_name: 'PowerShell', tool_input: { command: 'cd . >||& git status' }, tool_response: { stdout: gitStatus, stderr: '' } }, {}],
    ['claude powershell >&& operator skips filter', { tool_name: 'PowerShell', tool_input: { command: 'cd . >&& git status' }, tool_response: { stdout: gitStatus, stderr: '' } }, {}],
    ['claude surrogate boundary', { tool_name: 'Bash', tool_response: surrogate }, {}],
    ['claude escaped lone surrogate in JSON', lonePayload, {}],
    ['claude credential skips spill', { tool_name: 'Bash', tool_response: credential }, {}],
    ['claude never-compress Read', { tool_name: 'Read', tool_response: big }, {}],
    ['claude kill switch CHISLE_COMPRESS=0', { tool_name: 'Bash', tool_response: big }, { CHISLE_COMPRESS: '0' }],
    ['claude PURITANICAL_COMPRESS overrides CHISLE_COMPRESS', { tool_name: 'Bash', tool_response: big }, { CHISLE_COMPRESS: '0', PURITANICAL_COMPRESS: '1' }],
    ['claude unrecognized array shape skips', { tool_name: 'Bash', tool_response: [{ type: 'text', text: big }] }, {}],
    ['copilot bash elide + failure resultType', { toolName: 'bash', toolArgs: '{"command":"echo hi"}', sessionId: 'c1', toolResult: { resultType: 'failure', textResultForLlm: big } }, {}],
    ['copilot view never compressed', { toolName: 'view', toolResult: { resultType: 'success', textResultForLlm: big } }, {}],
    ['copilot defaultMode off skips', { toolName: 'bash', toolResult: { resultType: 'success', textResultForLlm: big } }, { PURITANICAL_DEFAULT_MODE: 'off' }],
  ];

  for (const [label, payload, extraEnv, withBom] of cases) {
    const nodeRoot = tempRoot(t, 'pur-par-node-');
    const rustRoot = tempRoot(t, 'pur-par-rust-');
    setupClaude(nodeRoot, 'on');
    setupClaude(rustRoot, 'on');
    const raw = typeof payload === 'string' ? payload : JSON.stringify(payload);
    const input = `${withBom ? '\uFEFF' : ''}${raw}`;
    const nr = invoke(process.execPath, [NODE_COMPRESS], input, baseEnv(nodeRoot, extraEnv));
    const rr = invoke(RUST_BIN, ['hook', 'compress-output'], input, baseEnv(rustRoot, extraEnv));
    assert.equal(rr.status, nr.status, `${label}: exit code`);
    assert.equal(rr.stderr, nr.stderr, `${label}: stderr`);
    assert.equal(normalizeRoot(rr.stdout, rustRoot), normalizeRoot(nr.stdout, nodeRoot), `${label}: stdout`);

    for (const sub of ['claude', 'copilot']) {
      const nStats = under(nodeRoot, sub, '.puritanical-compress-stats.json');
      const rStats = under(rustRoot, sub, '.puritanical-compress-stats.json');
      assert.equal(exists(rStats), exists(nStats), `${label}: ${sub} stats existence`);
      if (exists(nStats)) assert.deepEqual(readJson(rStats), readJson(nStats), `${label}: ${sub} stats JSON`);
      const nSpill = under(nodeRoot, sub, 'puritanical-spill');
      const rSpill = under(rustRoot, sub, 'puritanical-spill');
      assert.equal(exists(rSpill), exists(nSpill), `${label}: ${sub} spill dir existence`);
      if (exists(nSpill)) {
        const nf = [...listDir(nSpill)].sort((a, b) => a.localeCompare(b));
        const rf = [...listDir(rSpill)].sort((a, b) => a.localeCompare(b));
        assert.deepEqual(rf, nf, `${label}: ${sub} spill filenames`);
        for (const f of nf) assert.equal(readText(under(rSpill, f)), readText(under(nSpill, f)), `${label}: spill ${f}`);
      }
    }
  }
});

test('parity: compress-output sequential dedup matches Node (same tool_use_id vs second call)', { skip: !RUST_BIN }, (t) => {
  const big = bigOutput(100);
  const plain = bigOutput(40);
  const nodeRoot = tempRoot(t, 'pur-par-dedup-node-');
  const rustRoot = tempRoot(t, 'pur-par-dedup-rust-');
  setupClaude(nodeRoot, 'on');
  setupClaude(rustRoot, 'on');
  const nEnv = baseEnv(nodeRoot);
  const rEnv = baseEnv(rustRoot);

  for (const [step, payload] of [
    ['first call', { tool_name: 'Bash', tool_response: big, session_id: 's1', tool_use_id: 'u1' }],
    ['duplicate hook for same tool_use_id', { tool_name: 'Bash', tool_response: big, session_id: 's1', tool_use_id: 'u1' }],
    ['repeated cut keeps recovery', { tool_name: 'Bash', tool_response: big, session_id: 's1', tool_use_id: 'u2' }],
    ['plain output', { tool_name: 'Bash', tool_response: plain, session_id: 's1', tool_use_id: 'u3' }],
    ['same plain call', { tool_name: 'Bash', tool_response: plain, session_id: 's1', tool_use_id: 'u3' }],
    ['different agent', { tool_name: 'Bash', tool_response: plain, session_id: 's1', tool_use_id: 'u4', agent_id: 'worker' }],
    ['second plain call triggers dedup', { tool_name: 'Bash', tool_response: plain, session_id: 's1', tool_use_id: 'u5' }],
    ['structured result ends the repeat', { tool_name: 'Bash', tool_response: { stdout: big, stderr: '' }, session_id: 's1', tool_use_id: 'u6' }],
    ['plain output after another result', { tool_name: 'Bash', tool_response: plain, session_id: 's1', tool_use_id: 'u7' }],
  ]) {
    const input = JSON.stringify(payload);
    const nr = invoke(process.execPath, [NODE_COMPRESS], input, nEnv);
    const rr = invoke(RUST_BIN, ['hook', 'compress-output'], input, rEnv);
    assert.equal(rr.status, nr.status, step);
    assert.equal(normalizeRoot(rr.stdout, rustRoot), normalizeRoot(nr.stdout, nodeRoot), step);
  }
  assert.deepEqual(
    readJson(under(rustRoot, 'claude', '.puritanical-compress-last.json')),
    readJson(under(nodeRoot, 'claude', '.puritanical-compress-last.json')),
  );
});

test('parity: session spill index sorting matches Node byte-for-byte across ASCII punctuation and case', { skip: !RUST_BIN }, (t) => {
  const nodeRoot = tempRoot(t, 'pur-par-spill-node-');
  const rustRoot = tempRoot(t, 'pur-par-spill-rust-');
  setupClaude(nodeRoot, 'on');
  setupClaude(rustRoot, 'on');
  const nEnv = baseEnv(nodeRoot);
  const rEnv = baseEnv(rustRoot);
  for (const [tool, tag] of [
    ['mcp__srv__tool', 'under'],
    ['mcp__srv-tool', 'dash'],
    ['Bash', 'upper'],
  ]) {
    const input = JSON.stringify({
      tool_name: tool,
      tool_response: bigOutput(400, tag),
      session_id: 's-parity',
    });
    const nr = invoke(process.execPath, [NODE_COMPRESS], input, nEnv);
    const rr = invoke(RUST_BIN, ['hook', 'compress-output'], input, rEnv);
    assert.equal(rr.status, nr.status, tool);
    assert.equal(normalizeRoot(rr.stdout, rustRoot), normalizeRoot(nr.stdout, nodeRoot), tool);
  }
  const nSpill = under(nodeRoot, 'claude', 'puritanical-spill');
  const rSpill = under(rustRoot, 'claude', 'puritanical-spill');
  const nf = [...listDir(nSpill)].sort();
  const rf = [...listDir(rSpill)].sort();
  assert.deepEqual(rf, nf);
  for (const f of nf) {
    assert.equal(readText(under(rSpill, f)), readText(under(nSpill, f)), `spill file ${f}`);
  }
});

test('parity: hook run dependency guard, Antigravity no-op and wrapped runner match Node', { skip: !RUST_BIN }, (t) => {
  const depCases = [
    ['deny npm install', { tool_name: 'Bash', tool_input: { command: 'npm install lodash' } }, { PURITANICAL_GUARD_DEPS: '1' }],
    ['allow exempted global install', { tool_name: 'Bash', tool_input: { command: 'npm install -g typescript' } }, { PURITANICAL_GUARD_DEPS: '1' }],
    ['allow env-permitted package', { tool_name: 'Bash', tool_input: { command: 'cargo add serde' } }, { PURITANICAL_GUARD_DEPS: '1', PURITANICAL_GUARD_DEPS_ALLOW: 'serde' }],
    ['deny PowerShell pip install', { tool_name: 'PowerShell', tool_input: { command: 'pip install requests' } }, { PURITANICAL_GUARD_DEPS: '1' }],
  ];
  for (const [label, payload, extraEnv] of depCases) {
    const nodeRoot = tempRoot(t, 'pur-par-run-node-');
    const rustRoot = tempRoot(t, 'pur-par-run-rust-');
    const input = JSON.stringify(payload);
    const nr = invoke(process.execPath, [NODE_RUN], input, baseEnv(nodeRoot, extraEnv));
    const rr = invoke(RUST_BIN, ['hook', 'run'], input, baseEnv(rustRoot, extraEnv));
    assert.equal(rr.status, nr.status, label);
    assert.equal(rr.stdout, nr.stdout, label);
  }

  // Wrapped command runner parity: exit codes, filtered output, ENOENT 127, savings stats.
  const nodeRoot = tempRoot(t, 'pur-par-wrap-node-');
  const rustRoot = tempRoot(t, 'pur-par-wrap-rust-');
  // Drain the child's stdout pipe before exiting so both wrappers see all 300 lines.
  const script = "for (let i = 0; i < 300; i++) console.log('line ' + i + ' ' + 'x'.repeat(80)); process.exitCode = 3;";
  const nr = invoke(process.execPath, [NODE_RUN, '--state-dir', nodeRoot, '--', process.execPath, '-e', script], '', baseEnv(nodeRoot));
  const rr = invoke(RUST_BIN, ['hook', 'run', '--state-dir', rustRoot, '--', process.execPath, '-e', script], '', baseEnv(rustRoot));
  assert.equal(rr.status, 3);
  assert.equal(rr.status, nr.status);
  assert.match(nr.stdout, /line 299 /);
  assert.equal(normalizeRoot(rr.stdout, rustRoot), normalizeRoot(nr.stdout, nodeRoot));
  assert.equal(rr.stderr, nr.stderr);
  assert.deepEqual(
    readJson(under(rustRoot, '.puritanical-compress-stats.json')),
    readJson(under(nodeRoot, '.puritanical-compress-stats.json')),
  );

  // Overflow (> 4 MiB) runner parity: byte-for-byte stdout, stderr, exit code, spill and stats.
  const nodeOv = tempRoot(t, 'pur-par-ov-node-');
  const rustOv = tempRoot(t, 'pur-par-ov-rust-');
  const ovScript = [
    "const block = ('line filler ' + 'x'.repeat(110) + '\\n').repeat(512);",
    "process.stdout.write('HEAD-OV-0\\nHEAD-OV-1\\n');",
    'for (let i = 0; i < 80; i++) {',
    "  if (i === 40) process.stdout.write('Error: overflow-needle\\n');",
    '  process.stdout.write(block);',
    '}',
    "process.stdout.write('TAIL-OV-END\\n');",
    'process.exitCode = 5;',
  ].join('');
  const nOv = invoke(process.execPath, [NODE_RUN, '--state-dir', nodeOv, '--', process.execPath, '-e', ovScript], '', baseEnv(nodeOv));
  const rOv = invoke(RUST_BIN, ['hook', 'run', '--state-dir', rustOv, '--', process.execPath, '-e', ovScript], '', baseEnv(rustOv));
  assert.equal(rOv.status, 5);
  assert.equal(rOv.status, nOv.status);
  assert.equal(normalizeRoot(rOv.stdout, rustOv), normalizeRoot(nOv.stdout, nodeOv));
  assert.equal(rOv.stderr, nOv.stderr);
  assert.deepEqual(
    readJson(under(rustOv, '.puritanical-compress-stats.json')),
    readJson(under(nodeOv, '.puritanical-compress-stats.json')),
  );
  const nOvSpills = [...listDir(under(nodeOv, 'puritanical-spill'))].sort();
  const rOvSpills = [...listDir(under(rustOv, 'puritanical-spill'))].sort();
  assert.equal(rOvSpills.length, 1);
  assert.deepEqual(rOvSpills, nOvSpills);

  // Missing command parity: exit 127 + "<prog>: command not found\n"
  const missing = 'puritanical-nonexistent-cmd-xyz';
  const nMiss = invoke(process.execPath, [NODE_RUN, '--', missing], '', baseEnv(nodeRoot));
  const rMiss = invoke(RUST_BIN, ['hook', 'run', '--', missing], '', baseEnv(rustRoot));
  assert.equal(rMiss.status, 127);
  assert.equal(rMiss.status, nMiss.status);
  assert.equal(rMiss.stderr, nMiss.stderr);

  // Antigravity pass-through parity (malformed/unopted payload).
  const agInput = JSON.stringify({ toolCall: { name: 'run_command', args: { CommandLine: 'npm test' } } });
  const nAg = invoke(process.execPath, [NODE_RUN, '--antigravity'], agInput, baseEnv(nodeRoot, { CHISLE_ANTIGRAVITY_WRAP: '1' }));
  const rAg = invoke(RUST_BIN, ['hook', 'run', '--antigravity'], agInput, baseEnv(rustRoot, { CHISLE_ANTIGRAVITY_WRAP: '1' }));
  assert.equal(rAg.status, nAg.status);
  assert.equal(rAg.stdout, nAg.stdout);

  if (process.platform === 'win32') {
    const winOff = baseEnv(nodeRoot);
    winOff.puritanical_compress = '0';
    const winOffRust = baseEnv(rustRoot);
    winOffRust.puritanical_compress = '0';
    setupClaude(nodeRoot, 'on');
    setupClaude(rustRoot, 'on');
    const bigIn = JSON.stringify({ tool_name: 'Bash', tool_response: bigOutput(200) });
    assert.equal(
      invoke(RUST_BIN, ['hook', 'compress-output'], bigIn, winOffRust).stdout,
      invoke(process.execPath, [NODE_COMPRESS], bigIn, winOff).stdout,
      'windows lowercase kill switch',
    );
    const n256 = invoke(process.execPath, [NODE_RUN, '--', process.execPath, '-e', 'process.exit(256)'], '', baseEnv(nodeRoot));
    const r256 = invoke(RUST_BIN, ['hook', 'run', '--', process.execPath, '-e', 'process.exit(256)'], '', baseEnv(rustRoot));
    assert.equal(r256.status, 256);
    assert.equal(r256.status, n256.status);
  }
});
