#!/usr/bin/env node
/* global __dirname, process, require -- Node.js runtime */
// puritanical-run.js: the PreToolUse rewrite (what gets wrapped, what never does)
// and the runner (filtered output, the command's own exit status).
// Run: node --test tests/test_run.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const isolateWorkingDirectory = require('./fixtures/working-directory');

const { rewriteCommand, guardedPrograms } = require('../hooks/puritanical-run');

const RUNNER = path.join(__dirname, '..', 'hooks', 'puritanical-run.js');
const P = 'RUN ';
isolateWorkingDirectory();

test('rewrite: test/build/install segments wrapped, the rest left as written', () => {
  assert.equal(rewriteCommand('npm test', P), 'RUN npm test');
  assert.equal(rewriteCommand('cd app && CI=1 npx vitest run 2>&1 | tail -20', P), 'cd app && CI=1 RUN npx vitest run 2>&1 | tail -20');
  assert.equal(rewriteCommand('FOO="a b" cargo test; go build ./...', P), 'FOO="a b" RUN cargo test; RUN go build ./...');
  assert.equal(rewriteCommand('git status && pytest -q', P), 'git status && RUN pytest -q');
  for (const c of ['git status', 'ls -la', 'cargo run', 'docker build .', 'npm run dev', 'npm test | grep FAIL',
    'npm test -- --watch', 'sudo npm install', 'time npm test', 'echo "npm test"']) {
    assert.equal(rewriteCommand(c, P), null, c);
  }
});

test('rewrite: shell it cannot parse safely is never touched', () => {
  for (const c of ['npm test &', 'echo $(npm test)', 'echo `npm test`', '(cd a && npm test)', '{ npm test; }',
    'for f in a; do npm test; done', 'cat <<EOF\nnpm test\nEOF', 'npm test # run', 'npm test "unterminated',
    'RUN npm test']) {
    assert.equal(rewriteCommand(c, P), null, c);
  }
  assert.equal(rewriteCommand('npm test 2>&1 > out.log', P), 'RUN npm test 2>&1 > out.log');
  assert.equal(rewriteCommand('cd "${HOME}/a b" && go test ./...', P), 'cd "${HOME}/a b" && RUN go test ./...');
});

test('rewrite: programs named by deny/ask Bash rules are never wrapped', () => {
  assert.equal(rewriteCommand('npm install x', P, new Set(['npm'])), null);
  assert.equal(rewriteCommand('npm install x && go test', P, new Set(['npm'])), 'npm install x && RUN go test');
  assert.equal(rewriteCommand('go test', P, new Set(['*'])), null);
  const dir = process.cwd();
  const project = path.resolve('proj');
  const unconfigured = path.resolve('none');
  const inherited = guardedPrograms(project, unconfigured);
  fs.mkdirSync('proj/.claude', { recursive: true });
  fs.writeFileSync('proj/.claude/settings.json',
    JSON.stringify({ permissions: { deny: ['Bash(npm publish:*)', 'WebFetch'], ask: ['Bash(pip install *)'] } }));
  fs.writeFileSync('settings.json', JSON.stringify({ permissions: { deny: ['Bash'] } }));
  assert.deepEqual(guardedPrograms(path.join(project, 'sub'), unconfigured), new Set([...inherited, 'npm', 'pip']));
  assert.deepEqual(guardedPrograms(project, dir), new Set([...inherited, 'npm', 'pip', '*']));
});

function hook(payload, env = {}) {
  const r = spawnSync(process.execPath, [RUNNER], {
    input: JSON.stringify(payload), encoding: 'utf8',
    env: { ...process.env, PURITANICAL_DEFAULT_MODE: 'on', PURITANICAL_COMPRESS_WRAP: '', ...env },
  });
  return r.stdout ? JSON.parse(r.stdout).hookSpecificOutput.updatedInput.command : null;
}

test('hook: wraps only in bypassPermissions mode unless PURITANICAL_COMPRESS_WRAP=1', { skip: process.platform === 'win32' }, () => {
  const dir = process.cwd();
  const env = { CLAUDE_CONFIG_DIR: dir };
  assert.equal(hook({ tool_name: 'Bash', cwd: dir, permission_mode: 'bypassPermissions', tool_input: { command: 'npm test' } }, env), null, 'no flag file: puritanical off');
  fs.writeFileSync('.puritanical-active', 'on');
  const base = { tool_name: 'Bash', cwd: dir, tool_input: { command: 'npm test', description: 'd' } };
  const out = hook({ ...base, permission_mode: 'bypassPermissions' }, env);
  assert.ok(out && out.endsWith(' -- npm test') && out.includes('puritanical-run.js'), out);
  assert.equal(hook({ ...base, permission_mode: 'default' }, env), null);
  assert.ok(hook({ ...base, permission_mode: 'default' }, { ...env, PURITANICAL_COMPRESS_WRAP: '1' }));
  assert.equal(hook({ ...base, permission_mode: 'bypassPermissions' }, { ...env, PURITANICAL_COMPRESS_WRAP: '0' }), null);
  assert.equal(hook({ ...base, tool_name: 'Read', permission_mode: 'bypassPermissions' }, env), null);
});

test('runner: filters a failing run and keeps its exit status and streams', { skip: process.platform === 'win32' }, () => {
  const dir = process.cwd();
  const script = path.resolve('fake-test.js');
  const passes = Array.from({ length: 30 }, (_, i) => `--- PASS: TestOk${i} (0.00s)`).join('\n');
  fs.writeFileSync('fake-test.js', `process.stdout.write(${JSON.stringify(passes + '\n--- FAIL: TestBad (0.00s)\nFAIL\n')});
process.stderr.write('warn: flaky\\n'); process.exit(3);`);
  // `go test` classifies as a test command; node stands in for go.
  fs.writeFileSync('go', `#!/bin/sh\nexec "${process.execPath}" "${script}"\n`, { mode: 0o755 });
  const r = spawnSync(process.execPath, [RUNNER, '--', 'go', 'test', './...'], {
    encoding: 'utf8', env: { ...process.env, PATH: `${dir}${path.delimiter}${process.env.PATH}`, CLAUDE_CONFIG_DIR: dir },
  });
  assert.equal(r.status, 3);
  assert.equal(r.stdout, '--- FAIL: TestBad (0.00s)\nFAIL\n');
  assert.equal(r.stderr, 'warn: flaky\n');
  // stdout and stderr into one place (2>&1): order kept, all on stdout.
  fs.writeFileSync('fake-test.js', `const w = (s, t) => new Promise(r => setTimeout(() => { s.write(t); r(); }, 20));
(async () => { await w(process.stdout, 'out-1\\n'); await w(process.stderr, 'ERR-2\\n'); await w(process.stdout, 'out-3\\n'); process.exit(1); })();`);
  const both = spawnSync('/bin/sh', ['-c', `"${process.execPath}" "${RUNNER}" -- go test ./... 2>&1`], {
    encoding: 'utf8', env: { ...process.env, PATH: `${dir}${path.delimiter}${process.env.PATH}`, CLAUDE_CONFIG_DIR: dir },
  });
  assert.equal(both.status, 1);
  assert.equal(both.stdout, 'out-1\nERR-2\nout-3\n');
  const missing = spawnSync(process.execPath, [RUNNER, '--', 'puritanical-no-such-cmd'], { encoding: 'utf8' });
  assert.equal(missing.status, 127);
  assert.match(missing.stderr, /puritanical-no-such-cmd: command not found/);
});

const { addedPackages } = require('../hooks/puritanical-run');

test('guard: names the packages a command adds, and nothing else', () => {
  assert.deepEqual(addedPackages('npm install left-pad'), ['left-pad']);
  assert.deepEqual(addedPackages('cd app && CI=1 pnpm add -D @scope/pkg@1.2 vitest'), ['@scope/pkg', 'vitest']);
  assert.deepEqual(addedPackages('cargo add serde; pip install requests==2.0 | tee log'), ['serde', 'requests']);
  assert.deepEqual(addedPackages('yarn add a\nuv add b\ngo get c\nbun i d\npip3 install e'), ['a', 'b', 'c', 'd', 'e']);
  for (const [c, want] of [['npm install --prefix app', []], ['pnpm install --filter web', []], ['npm install --omit dev', []],
    ['pip install --index-url https://x pkg', ['pkg']], ['cargo add serde --features derive', ['serde']]]) {
    assert.deepEqual(addedPackages(c), want, c);
  }
  for (const c of ['npm install', 'npm ci', 'npm test', 'npm install -g left-pad', 'pip install -r requirements.txt',
    'pip install -e .', 'npm install ./local', 'cargo build', 'echo hi', '']) {
    assert.deepEqual(addedPackages(c), [], c);
  }
});

function guardHook(payload, env = {}, raw) {
  const r = spawnSync(process.execPath, [RUNNER], {
    input: raw === undefined ? JSON.stringify(payload) : raw, encoding: 'utf8',
    env: { ...process.env, PURITANICAL_GUARD_DEPS: '', PURITANICAL_GUARD_DEPS_ALLOW: '', ...env },
  });
  return { status: r.status, out: r.stdout ? JSON.parse(r.stdout).hookSpecificOutput : null };
}

test('guard hook: off by default, denies a new dependency when opted in, fails open', { skip: process.platform === 'win32' }, () => {
  const add = { tool_name: 'Bash', tool_input: { command: 'npm install left-pad' } };
  assert.equal(guardHook(add).out, null, 'off unless PURITANICAL_GUARD_DEPS=1');
  const denied = guardHook(add, { PURITANICAL_GUARD_DEPS: '1' });
  assert.equal(denied.status, 0);
  assert.equal(denied.out.permissionDecision, 'deny');
  assert.match(denied.out.permissionDecisionReason, /left-pad/);
  assert.match(denied.out.permissionDecisionReason, /PURITANICAL_GUARD_DEPS_ALLOW=left-pad/);
  assert.match(denied.out.permissionDecisionReason, /PURITANICAL_GUARD_DEPS=0/);
  const on = { PURITANICAL_GUARD_DEPS: '1' };
  assert.equal(guardHook(add, { ...on, PURITANICAL_GUARD_DEPS_ALLOW: 'Left-Pad, other' }).out, null, 'allow list');
  assert.equal(guardHook({ ...add, tool_input: { command: 'npm install' } }, on).out, null, 'adds nothing');
  assert.equal(guardHook({ ...add, tool_name: 'Read' }, on).out, null, 'not Bash');
  assert.equal(guardHook({ tool_name: 'Bash' }, on).out, null, 'no command');
  assert.deepEqual(guardHook(null, on, '{not json'), { status: 0, out: null }, 'a hook bug never blocks');
});
