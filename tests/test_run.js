#!/usr/bin/env node
/* global __dirname, process, require -- Node.js runtime */
// puritanical-run.js: the PreToolUse rewrite (what gets wrapped, what never does)
// and the runner (filtered output, the command's own exit status).
// Run: node --test tests/test_run.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { Buffer } = require('node:buffer');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const isolateWorkingDirectory = require('./fixtures/working-directory');
const {
  absolutePath, under, makeDir, writeText, listDir, linkStat,
} = require('./helpers/sandbox');

const {
  rewriteCommand, guardedPrograms, antigravityGuarded,
  collectClaudeBashRules, createStreamCapture, filterCapture, loadRunContext, MAX_CAPTURE_BYTES, WINDOW_BYTES,
} = require('../hooks/puritanical-run');
const { salvageLine } = require('../hooks/puritanical-core-wasm.cjs');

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
    'RUN npm test', "echo $'\\'; npm test; x\\''", "npm test $'a b'"]) {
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

// Antigravity's PreToolUse answer for one run_command payload, with HOME as the fixture home.
// A variable given as undefined is left out of the hook's environment.
function agy(input, env = {}) {
  const all = { ...process.env, HOME: process.cwd(), PURITANICAL_DEFAULT_MODE: 'on', PURITANICAL_COMPRESS_WRAP: '', PURITANICAL_ANTIGRAVITY_WRAP: '', ...env };
  const r = spawnSync(process.execPath, [RUNNER, '--antigravity'], {
    input: typeof input === 'string' ? input : JSON.stringify(input), encoding: 'utf8',
    env: Object.fromEntries(Object.entries(all).filter(([, v]) => v !== undefined)),
  });
  assert.equal(r.status, 0);
  return JSON.parse(r.stdout);
}
// A run_command payload from an Antigravity CLI session: its transcript lives in the CLI's app data folder.
const transcript = (host) => path.join(process.cwd(), '.gemini', host, 'brain', 'c1', '.system_generated', 'logs', 'transcript.jsonl'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
const agyCall = (CommandLine, name = 'run_command', host = 'antigravity-cli') => ({
  toolCall: { id: 't', name, args: { CommandLine, WaitMsBeforeAsync: 5000 } }, hookEventName: 'PreToolUse', conversationId: 'c1', transcriptPath: transcript(host),
});
const agySettings = (s) => {
  fs.mkdirSync('.gemini/antigravity-cli', { recursive: true });
  fs.writeFileSync('.gemini/antigravity-cli/settings.json', typeof s === 'string' ? s : JSON.stringify(s));
};
const ON = { PURITANICAL_ANTIGRAVITY_WRAP: '1' };
const pass = { decision: 'allow' };
// The answer with the opt-in set, after checking that without it the hook changes nothing.
function wrapped(input, env = {}) {
  assert.deepEqual(agy(input, env), pass, 'not opted in');
  return agy(input, { ...env, ...ON });
}

test('antigravity: only PURITANICAL_ANTIGRAVITY_WRAP=1 turns the rewrite on, with no old-name alias', { skip: process.platform === 'win32' }, () => {
  const unset = { PURITANICAL_COMPRESS_WRAP: undefined, PURITANICAL_ANTIGRAVITY_WRAP: undefined };
  for (const name of ['PURITANICAL_COMPRESS_WRAP', 'CHISLE_COMPRESS_WRAP', 'CHISLE_ANTIGRAVITY_WRAP']) {
    assert.deepEqual(agy(agyCall('npm test'), { ...unset, [name]: '1' }), pass, name);
  }
  assert.ok(agy(agyCall('npm test'), { ...unset, PURITANICAL_ANTIGRAVITY_WRAP: '1' }).overwrite, 'the new variable alone');
  assert.ok(agy(agyCall('npm test'), { ...unset, PURITANICAL_COMPRESS_WRAP: '0', PURITANICAL_ANTIGRAVITY_WRAP: '1' }).overwrite, 'PURITANICAL_COMPRESS_WRAP=0 leaves Antigravity on');
});

test('antigravity: wraps run_command only with PURITANICAL_ANTIGRAVITY_WRAP=1, whatever toolPermission says', { skip: process.platform === 'win32' }, () => {
  assert.ok(wrapped(agyCall('npm test')).overwrite, 'opt-in without settings');
  agySettings({ toolPermission: 'always-proceed' });
  const out = wrapped(agyCall('cd app && npm test'));
  assert.equal(out.decision, 'allow', 'never approves on its own');
  const state = path.join(process.cwd(), '.gemini', 'config');
  assert.equal(out.overwrite.CommandLine, `cd app && ${process.execPath} ${RUNNER} --state-dir ${state} -- npm test`);
  assert.deepEqual(Object.keys(out.overwrite), ['CommandLine'], 'only CommandLine is replaced');
  assert.deepEqual(agy(agyCall(out.overwrite.CommandLine), ON), pass, 'already wrapped');
  assert.deepEqual(agy(agyCall('git status'), ON), pass, 'nothing to wrap');
  assert.deepEqual(agy(agyCall('npm test', 'read_file'), ON), pass, 'not run_command');
  for (const env of [{ PURITANICAL_ANTIGRAVITY_WRAP: '0' }, { ...ON, PURITANICAL_COMPRESS: '0' }, { ...ON, PURITANICAL_COMPRESS_FILTERS: '0' }, { ...ON, PURITANICAL_DEFAULT_MODE: 'off' }]) {
    assert.deepEqual(agy(agyCall('npm test'), env), pass, JSON.stringify(env));
  }
  agySettings({ toolPermission: 'request-review' });
  assert.ok(wrapped(agyCall('npm test')).overwrite, 'request-review, opted in');
  agySettings('{"toolPermission": "always-proceed",');
  assert.deepEqual(agy(agyCall('npm test'), ON), pass, 'unreadable settings: its rules are unknown');
});

test('antigravity: programs named by deny or ask rules are never wrapped', { skip: process.platform === 'win32' }, () => {
  agySettings({ permissions: { deny: ['command(npm install)', 'read_file(.env)', 'write_file(src/)', 'read_url(a.com)'],
    ask: ['unsandboxed(cargo)', 'execute_url(b.com)', 'download_url(c.com)', 'mcp(sql/x)'] } });
  const line = wrapped(agyCall('npm install x && cargo test && go test ./...')).overwrite.CommandLine;
  assert.ok(line.startsWith('npm install x && cargo test && ') && line.endsWith(' -- go test ./...'), line);
  for (const rule of ['command(*)', 'command(regex:npm .*)', 'command()', 'command("")', 'command(|)', 'unsandboxed(npm run *)', 'command(FOO=1 go test)', 'command(FOO=1)']) {
    agySettings({ toolPermission: 'always-proceed', permissions: { ask: [rule] } });
    assert.deepEqual(agy(agyCall('FOO=1 go test ./...'), ON), pass, rule);
  }
  assert.deepEqual(antigravityGuarded(undefined), new Set());
  assert.deepEqual(antigravityGuarded({ deny: ['command(FOO=1 npm install)'] }), new Set(['FOO=1', 'npm', 'install']));
});

test('antigravity: a rule it does not recognise wraps nothing', { skip: process.platform === 'win32' }, () => {
  for (const rule of ['Command(npm)', ' command(npm)', 'command', 'command(npm', 'run(npm)']) {
    agySettings({ permissions: { deny: [rule] } });
    assert.deepEqual(agy(agyCall('go test ./...'), ON), pass, rule);
  }
});

test('antigravity: a quoted or escaped program word or assignment is not wrapped while a rule guards a program', { skip: process.platform === 'win32' }, () => {
  agySettings({ permissions: { deny: ['command(/usr/bin/npm)', 'command(npm)', 'command(FOO=1)'] } });
  for (const cmd of ['/usr/"bin"/npm test', '"/usr/bin"/npm test', '\\npm test', 'FOO="1" go test', "FOO='1' go test", 'FOO=\\1 go test',
    'env FOO="1" go test', 'env F\\OO=1 go test', "env 'FOO=1' go test"]) {
    assert.deepEqual(agy(agyCall(cmd), ON), pass, cmd);
  }
  assert.ok(agy(agyCall('go test ./...'), ON).overwrite, 'other programs still wrap');
  assert.equal(rewriteCommand('FOO="1" go test', P, new Set(['npm'])), null);
  assert.equal(rewriteCommand('FOO="1" go test', P), 'FOO="1" RUN go test', 'no rule, nothing to keep matching');
});

// The shell splits words at these operators too, so a rule word written against one is still that word.
const OPERATOR_FORMS = ['pytest|tail -5', 'echo hi;pytest|tail -2', 'go vet&&pytest|head', 'go vet||pytest', 'pytest&', 'pytest>out.txt',
  'pytest 2>&1|tail', 'pytest<in.txt', '(pytest)', '`pytest`', 'echo $(pytest)', 'go test>pytest', 'go test |pytest'];

// True when no wrapped segment (from the prefix, `RUN ` or the runner's ` -- `, to the next `;`, `&&` or `||`) holds pytest.
const pytestLeft = (line) => !line || !/(?:RUN | -- )(?:(?!&&|\|\||;).)*pytest/.test(line);

test('both hosts: a rule word next to a shell operator is still never wrapped', { skip: process.platform === 'win32' }, () => {
  assert.ok(!pytestLeft('go vet&&RUN pytest|head') && pytestLeft('RUN go vet&&pytest|head'), 'the check itself');
  for (const list of ['deny', 'ask']) {
    agySettings({ permissions: { [list]: ['command(pytest)'] } });
    for (const cmd of OPERATOR_FORMS) assert.ok(pytestLeft((agy(agyCall(cmd), ON).overwrite || {}).CommandLine), `${list} ${cmd}`);
    assert.ok(agy(agyCall('go test|tail -5'), ON).overwrite, `${list}: no rule word, still wrapped`);
    // A rule word holding an operator or quotes is split and unquoted the same way.
    for (const rule of ['command(pytest|tail)', 'command("pytest")']) {
      agySettings({ permissions: { [list]: [rule] } });
      assert.deepEqual(agy(agyCall('pytest |tail -5'), ON), pass, `${list} ${rule}`);
    }
    fs.mkdirSync('cc', { recursive: true });
    fs.writeFileSync('cc/settings.json', JSON.stringify({ permissions: { [list]: ['Bash(pytest:*)'] } }));
    const guarded = guardedPrograms(null, 'cc');
    for (const cmd of OPERATOR_FORMS) assert.ok(pytestLeft(rewriteCommand(cmd, P, guarded)), `Claude Code ${list} ${cmd}`);
    assert.equal(rewriteCommand('go test|tail -5', P, guarded), 'RUN go test|tail -5');
  }
});

test('antigravity: rules or settings it cannot read wrap nothing', { skip: process.platform === 'win32' }, () => {
  for (const permissions of ['x', 7, null, [], { deny: { a: 'command(npm)' } }, { ask: 'command(npm)' }, { deny: [7] }, { ask: [null] }]) {
    agySettings({ toolPermission: 'always-proceed', permissions });
    assert.deepEqual(agy(agyCall('go test ./...'), ON), pass, JSON.stringify(permissions));
  }
  for (const settings of ['[]', '7', '"always-proceed"', 'null']) {
    agySettings(settings);
    assert.deepEqual(agy(agyCall('go test ./...'), ON), pass, settings);
  }
});

test('antigravity: only an Antigravity CLI session is rewritten', { skip: process.platform === 'win32' }, () => {
  agySettings({ toolPermission: 'always-proceed' });
  assert.ok(wrapped(agyCall('go test ./...')).overwrite, 'CLI session');
  const tilde = { ...agyCall('go test ./...'), transcriptPath: '~/.gemini/antigravity-cli/brain/c1/.system_generated/logs/transcript.jsonl' };
  assert.ok(wrapped(tilde).overwrite, 'CLI session, path written with ~ as in the documentation');
  // A home holding a replacement pattern still expands ~ literally.
  assert.ok(wrapped(tilde, { HOME: path.join(process.cwd(), "h$&$'me") }).overwrite, 'home with $& and $\'');
  const app = agyCall('go test ./...', 'run_command', 'antigravity');
  const ide = agyCall('go test ./...', 'run_command', 'antigravity-ide');
  const unknown = { ...app };
  delete unknown.transcriptPath;
  const cli = path.join(process.cwd(), '.gemini', 'antigravity-cli');
  const escaped = { ...app, transcriptPath: cli + '/../antigravity/brain/c1/.system_generated/logs/transcript.jsonl' };
  // Under the CLI folder but not where the documentation puts a transcript, or another conversation's.
  const elsewhere = { ...app, transcriptPath: cli + '/settings.json' };
  const nested = { ...app, transcriptPath: cli + '/brain/c1/x/.system_generated/logs/transcript.jsonl' };
  const otherId = { ...agyCall('go test ./...'), conversationId: 'c2' };
  for (const env of [{}, ON]) {
    for (const [what, payload] of Object.entries({ app, ide, unknown, escaped, elsewhere, nested, otherId, number: { ...app, transcriptPath: 7 } })) {
      assert.deepEqual(agy(payload, env), { decision: 'allow' }, what + JSON.stringify(env));
    }
  }
});

test('antigravity: a background or daemon command is not wrapped', { skip: process.platform === 'win32' }, () => {
  agySettings({ toolPermission: 'always-proceed' });
  const call = agyCall('go test ./...');
  call.toolCall.args.IsDaemon = true;
  assert.deepEqual(agy(call, ON), pass);
});

test('antigravity: any payload it does not recognise passes through unchanged', () => {
  for (const input of ['{not json', 'null', '7', '{}', { toolCall: null }, { toolCall: { name: 'run_command' } },
    { toolCall: { name: 'run_command', args: { CommandLine: 42 } } }, { tool_name: 'Bash', tool_input: { command: 'npm test' } }]) {
    assert.deepEqual(agy(input, ON), { decision: 'allow' }, JSON.stringify(input));
  }
});

test('runner: --state-dir keeps savings out of the Claude Code folder', { skip: process.platform === 'win32' }, () => {
  const dir = process.cwd();
  const lines = Array.from({ length: 30 }, (_, i) => `--- PASS: TestOk${i} (0.00s)`).join('\n');
  fs.writeFileSync('fake-test.js', `process.stdout.write(${JSON.stringify(lines + '\n--- FAIL: TestBad (0.00s)\nFAIL\n')}); process.exit(3);`);
  fs.writeFileSync('go', `#!/bin/sh\nexec "${process.execPath}" "${path.resolve('fake-test.js')}"\n`, { mode: 0o755 });
  fs.mkdirSync('claude');
  const r = spawnSync(process.execPath, [RUNNER, '--state-dir', path.resolve('agy'), '--', 'go', 'test'], {
    encoding: 'utf8', env: { ...process.env, PATH: `${dir}${path.delimiter}${process.env.PATH}`, CLAUDE_CONFIG_DIR: path.resolve('claude') },
  });
  assert.equal(r.status, 3);
  assert.equal(r.stdout, '--- FAIL: TestBad (0.00s)\nFAIL\n');
  assert.ok(JSON.parse(fs.readFileSync('agy/.puritanical-compress-stats.json', 'utf8')).savedChars > 0);
  assert.deepEqual(fs.readdirSync('claude'), []);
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

test('guardedPrograms: existing unreadable, oversized or malformed settings fail closed', () => {
  const base = absolutePath('fail-closed');
  makeDir(base, { recursive: true });
  writeText(under(base, 'settings.json'), '{not json');
  assert.ok(guardedPrograms(null, base).has('*'), 'malformed JSON fails closed');

  const nonObj = absolutePath('non-obj');
  makeDir(nonObj, { recursive: true });
  writeText(under(nonObj, 'settings.json'), 'null');
  assert.equal(guardedPrograms(null, nonObj).has('*'), false, 'null JSON has no rules');

  const badDir = absolutePath('dir-as-settings');
  makeDir(under(badDir, 'settings.json'), { recursive: true });
  assert.ok(guardedPrograms(null, badDir).has('*'), 'directory at settings path fails closed');

  const big = absolutePath('oversized');
  makeDir(big, { recursive: true });
  writeText(under(big, 'settings.json'), 'x'.repeat(4 * 1024 * 1024 + 1));
  assert.ok(guardedPrograms(null, big).has('*'), 'oversized settings fails closed');

  const eaccesOut = new Set();
  collectClaudeBashRules('x', eaccesOut, () => { const e = new Error('denied'); e.code = 'EACCES'; throw e; });
  assert.ok(eaccesOut.has('*'), 'EACCES fails closed');
});

test('capture: bounded stream capture, salvage centering, surrogate safety and spill callback', () => {
  assert.equal(MAX_CAPTURE_BYTES, 4 * 1024 * 1024);
  assert.equal(WINDOW_BYTES, 64 * 1024);

  // Exact limit stays full, empty chunks and strings accepted.
  const exact = createStreamCapture({ maxBytes: 8, windowBytes: 16, headLines: 2, onSpill: () => 'unused' });
  exact.push('');
  exact.push('abcd');
  exact.push(Buffer.from('efgh'));
  const exactRes = exact.finish({ maxChars: 100, headLines: 2, tailLines: 2 });
  assert.equal(exactRes.overflowed, false);
  assert.equal(exactRes.buffer.toString('utf8'), 'abcdefgh');

  // salvageLine centering, error-like scrubbing and surrogate-pair boundaries.
  assert.equal(salvageLine('compiling crate foo'), null);
  assert.equal(salvageLine('error-like text is ignored'), null);
  assert.equal(salvageLine('Error: short failure'), 'Error: short failure');
  const emojiLong = `${'😀'.repeat(120)}Error: boom${'😀'.repeat(120)}`;
  const centered = salvageLine(emojiLong);
  assert.ok(centered.startsWith('\u2026') && centered.endsWith('\u2026') && centered.includes('Error: boom'));
  const startLong = `Error: head${'a'.repeat(350)}`;
  assert.ok(!salvageLine(startLong).startsWith('\u2026') && salvageLine(startLong).endsWith('\u2026'));
  const endLong = `${'a'.repeat(350)} Error: tail`;
  assert.ok(salvageLine(endLong).startsWith('\u2026') && !salvageLine(endLong).endsWith('\u2026'));

  // filterCapture preserves raw output when transform is missing or throws, and returns transformed output otherwise.
  const okCap = createStreamCapture({ maxBytes: 1024 });
  okCap.push('hello world\n');
  assert.equal(filterCapture(okCap, { maxChars: 100, headLines: 2, tailLines: 2 }, null, 'cmd', null).out.toString('utf8'), 'hello world\n');
  assert.equal(filterCapture(okCap, { maxChars: 100, headLines: 2, tailLines: 2 }, null, 'cmd', () => { throw new Error('boom'); }).out.toString('utf8'), 'hello world\n');
  assert.equal(filterCapture(okCap, { maxChars: 100, headLines: 2, tailLines: 2 }, null, 'cmd', () => 'hi').out, 'hi\n');

  // Multi-line overflow: head, 12 salvaged errors (limit), tail dedup, spill path.
  let spilledBytes = 0;
  const multi = createStreamCapture({
    maxBytes: 64,
    windowBytes: 64,
    headLines: 2,
    onSpill: (prefix) => { spilledBytes = prefix.length; return '/tmp/Bash-abc123456789.txt'; },
  });
  let body = 'head-0\nhead-1\n';
  for (let i = 0; i < 14; i++) body += `Error: failure ${i} in middle\n`;
  body += 'tail-0\ntail-1\n';
  for (let i = 0; i < body.length; i += 17) multi.push(body.slice(i, i + 17));
  const multiRes = multi.finish({ maxChars: 120, headLines: 2, tailLines: 2 });
  assert.equal(multiRes.overflowed, true);
  assert.equal(spilledBytes, 64);
  assert.match(multiRes.text, /^head-0\nhead-1\n\.\.\. \[puritanical: streamed /);
  assert.match(multiRes.text, /12 error-like lines \(limit\)\./);
  assert.match(multiRes.text, /First 64 bytes saved to \/tmp\/Bash-abc123456789\.txt/);
  assert.ok(multiRes.text.endsWith('tail-0\ntail-1\n'));

  // Giant single line with emojis at cut boundary, throwing onSpill caught, and trailing newline.
  const single = createStreamCapture({
    maxBytes: 32,
    windowBytes: 32,
    headLines: 2,
    onSpill: () => { throw new Error('disk full'); },
  });
  const giant = `${'😀'.repeat(6)}${'x'.repeat(5000)}${'😀'.repeat(6)}\n`;
  single.push(giant);
  const singleRes = single.finish({ maxChars: 22, headLines: 2, tailLines: 2 });
  assert.equal(singleRes.overflowed, true);
  assert.equal(singleRes.spillPath, null);
  assert.match(singleRes.text, /kept head and tail\.\] \.\.\./);
  assert.ok(singleRes.text.endsWith('\n'));

  // Multi-line with giant first/middle/last lines, no trailing newline, and salvaged line inside tail excluded.
  const weird = createStreamCapture({ maxBytes: 32, windowBytes: 32, headLines: 1 });
  weird.push(`${'A'.repeat(40)}\n${'B'.repeat(5000)}\nWarning: mid\n${'Z'.repeat(40)}`);
  const weirdRes = weird.finish({ maxChars: 20, headLines: 1, tailLines: 1 });
  assert.ok(weirdRes.text.startsWith('AAAAAAAAAA\n'));
  assert.match(weirdRes.text, /1 error-like line\(s\) below\./);
  assert.ok(weirdRes.text.includes('\nWarning: mid\n') && weirdRes.text.endsWith('\nZZZZZZZZZZ'));

  const tailOnly = createStreamCapture({ maxBytes: 16, windowBytes: 128, headLines: 1 });
  tailOnly.push('h0\nok-1\nok-2\nError: in-tail\ntail-last\n');
  tailOnly.push('');
  const tailOnlyRes = tailOnly.finish({ maxChars: 200, headLines: 1, tailLines: 2 });
  assert.equal(tailOnlyRes.text.includes('error-like'), false);
  assert.equal(tailOnlyRes.text.split('Error: in-tail').length - 1, 1);

  // tailLines === 0 returns empty tail cleanly (matching Rust), and loadRunContext falls back safely if modules fail.
  const noTail = createStreamCapture({ maxBytes: 4, windowBytes: 64, headLines: 1 });
  noTail.push('h0\nm1\nm2\n');
  assert.match(noTail.finish({ maxChars: 100, headLines: 1, tailLines: 0 }).text, /kept first 1, last 0\./);
  const fallbackCtx = loadRunContext('/tmp/state', () => { throw new Error('missing wasm'); });
  assert.equal(fallbackCtx.transform, null);
  assert.equal(fallbackCtx.onSpill, null);
  assert.equal(fallbackCtx.dir, '/tmp/state');
});

test('runner: bounded memory preserves exit code, head, middle error and tail past heap cap', () => {
  const stateDir = absolutePath('bounded-state');
  makeDir(stateDir, { recursive: true });
  const childCode = `
    const chunk = 'ok filler line ' + 'x'.repeat(110) + '\\n';
    const block = chunk.repeat(512);
    process.stdout.write('HEAD-MARKER-0\\n');
    for (let i = 0; i < 800; i++) {
      if (i === 400) process.stdout.write('Error: middle-failure-marker\\n');
      process.stdout.write(block);
    }
    process.stdout.write('TAIL-MARKER-END\\n');
    process.exitCode = 3;
  `;
  const r = spawnSync(
    process.execPath,
    ['--max-old-space-size=64', RUNNER, '--state-dir', stateDir, '--', process.execPath, '-e', childCode],
    { encoding: 'utf8', env: { ...process.env, CLAUDE_CONFIG_DIR: stateDir } },
  );
  assert.equal(r.status, 3, r.stderr);
  assert.ok(r.stdout.startsWith('HEAD-MARKER-0\n'), 'head preserved');
  assert.ok(r.stdout.includes('... [puritanical: streamed '), 'streamed marker emitted');
  assert.ok(r.stdout.includes('Error: middle-failure-marker'), 'middle error salvaged');
  assert.ok(r.stdout.endsWith('TAIL-MARKER-END\n'), 'tail preserved');
  const spillDir = under(stateDir, 'puritanical-spill');
  const spills = listDir(spillDir).filter(n => n.endsWith('.txt'));
  assert.equal(spills.length, 1);
  assert.equal(linkStat(under(spillDir, spills[0])).size, MAX_CAPTURE_BYTES);
});

const { addedPackages } = require('../hooks/puritanical-run');

test('guard: names the packages a command adds, and nothing else', () => {
  const cases = [
    // the names it reads
    ['npm install left-pad', ['left-pad']],
    ['cd app && CI=1 pnpm add -D @scope/pkg@1.2 vitest', ['@scope/pkg', 'vitest']],
    ['cargo add serde; pip install requests==2.0 | tee log', ['serde', 'requests']],
    ['yarn add a\nuv add b\ngo get c\nbun i d\npip3 install e', ['a', 'b', 'c', 'd', 'e']],
    ['npm i a && npm add b && pnpm install c && pnpm i d && bun add e && bun install f', ['a', 'b', 'c', 'd', 'e', 'f']],
    ['npm install left-pad 2>&1 | tail -5', ['left-pad']],
    // a redirect is not a package
    ['npm install 2>&1 | tail -20', []], ['npm install > install.log', []], ['npm install > /dev/null 2>&1', []],
    ['npm install < in.txt', []], ['npm install &> out.log', []],
    // go module paths have 3 or more segments
    ['go get github.com/spf13/cobra@v1.8.0', ['github.com/spf13/cobra']], ['go get -u golang.org/x/net', ['golang.org/x/net']],
    ['go get -t example.com/pkg', ['example.com/pkg']], ['go get -u ./...', []], ['go get -t ./...', []], ['go get', []],
    // quotes, comments, heredocs and what follows a pipe are not read
    ["cat > README.md <<'EOF'\nnpm install left-pad\nEOF", []],
    ['git commit -m "Remove dep\n\nnpm install left-pad\nno longer needed"', []],
    ['echo "first; npm install left-pad now"', []], ['grep -rn "x | npm install foo" docs', []],
    ['npm install # left-pad', []], ['yes | npm install left-pad', []], ['npm install left-pad &', []],
    ['npm install left-pad $(cat extra)', []], ['(npm install left-pad)', []], ['sudo npm install left-pad', []],
    ['npm install left-pad|tee log', ['left-pad']],
    // a quoted name, an extras marker
    ['npm install "left-pad"', ['left-pad']], ["pip install 'requests>=2,<3'", ['requests']],
    ['pip install requests[socks]', ['requests']], ["uv add 'httpx[http2]'", ['httpx']],
    // only a global or dry-run command is exempt; -r -e -c take a file
    ['npm install -g left-pad', []], ['npm install --global left-pad', []], ['pip install --dry-run requests', []],
    ['pip install -r requirements.txt', []], ['pip install --requirement requirements.txt', []], ['pip install -e .', []],
    ['pip install --editable .', []], ['pip install -c constraints.txt requests', ['requests']],
    ['pip install -r requirements.txt requests', ['requests']], ['pip install -e . requests', ['requests']],
    ['pip install --constraint c.txt requests', ['requests']], ['uv add -r requirements.txt', []],
    // short flags that mean different things per tool
    ['pnpm add -w lodash', ['lodash']], ['pnpm add -D -w typescript', ['typescript']], ['pnpm add -r lodash', ['lodash']],
    ['yarn add -C left-pad', ['left-pad']], ['npm install -w web', []], ['npm install --workspace web', []],
    ['pip install -t vendor requests', ['requests']], ['uv add --editable pkg', ['pkg']], ['uv add --group dev pytest', ['pytest']],
    // value flags: the value is not a package
    ['npm install --prefix app', []], ['pnpm install --filter web', []], ['npm install --omit dev', []],
    ['pip install --index-url https://x pkg', ['pkg']], ['cargo add serde --features derive', ['serde']],
    ['pnpm install --reporter append-only', []], ['npm install --cpu x64 --os linux', []],
    ['npm install --install-strategy hoisted', []], ['npm install --depth 0', []], ['npm install --otp 123456', []],
    ['bun install --backend hardlink', []], ['pip install --no-cache-dir --root-user-action ignore .', []],
    ['pip install --timeout 60 .', []], ['pip install --progress-bar off .', []], ['pip install --find-links wheels .', []],
    ['pip install -f wheels .', []], ['pnpm install --reporter=append-only', []],
    // a quoted value with a space is one word
    ['npm install --prefix "my app"', []], ['npm install --prefix="my app"', []], ['pip install -r "requirements dev.txt"', []],
    ['pip install -e "/Users/me/My Project"', []], ['FOO="a b" npm install left-pad', ['left-pad']],
    [`uv add "requests>=2; python_version < '3.12'"`, ['requests']],
    // -f is a switch for npm and bun, a value flag for pip
    ['npm install -f left-pad', ['left-pad']], ['npm i -f left-pad', ['left-pad']], ['bun add -f left-pad', ['left-pad']],
    ['npm install -f', []],
    // a line with any of these is not inspected at all, for every command on it
    ['npm install left-pad # needed', []], ['cd $(git rev-parse --show-toplevel) && npm install left-pad', []],
    ['echo `date` ; npm install left-pad', []], ['npm install @types/{node,react}', []], ['npm install left-pad |& tee log', []],
    ['npm install left-pad <<< x', []], ['npm install "left-pad', []], ['npm install left-pad && (cd docs; ls)', []],
    ['npm install left-pad; sleep 1 &', []],
    // a continued line is inspected
    ['npm install \\\nleft-pad', ['left-pad']], ['npm \\\ninstall left-pad', ['left-pad']],
    // a backslash escapes a quote or a space
    ["npm install it\\'s left-pad", ['left-pad']], ['npm install --prefix=my\\ app', []], ['npm install --prefix my\\ app', []],
    ['pip install -r my\\ reqs.txt', []], ['npm install --prefix "a \\"b\\" c"', []],
    // -p is --save-prod or --production for npm and bun, a value flag for cargo and uv
    ['npm install -p left-pad', ['left-pad']], ['bun add -p left-pad', ['left-pad']], ['npm install -p', []],
    ['cargo add -p crate serde', ['serde']], ['uv add -p 3.12 requests', ['requests']],
    // nothing added
    ['npm install', []], ['npm ci', []], ['npm test', []], ['npm install ./local', []], ['cargo build', []], ['echo hi', []], ['', []],
  ];
  const wrong = cases.map(([c, want]) => [c, want, addedPackages(c)]).filter(([, want, got]) => String(want) !== String(got));
  assert.deepEqual(wrong, []);
});

test('guard: adversarial input stays fast', () => {
  const t = Date.now();
  for (const c of ['1'.repeat(50000), `npm install ${'1'.repeat(50000)}`, `npm install ${'"'.repeat(50000)}`,
    `npm install ${'['.repeat(50000)}`, `npm install ${'2>'.repeat(25000)}`]) addedPackages(c);
  assert.ok(Date.now() - t < 2000);
});

function guardHook(payload, env = {}, raw) {
  const r = spawnSync(process.execPath, [RUNNER], {
    input: raw === undefined ? JSON.stringify(payload) : raw, encoding: 'utf8',
    env: { ...process.env, PURITANICAL_GUARD_DEPS: '', PURITANICAL_GUARD_DEPS_ALLOW: '', ...env },
  });
  return { status: r.status, out: r.stdout ? JSON.parse(r.stdout).hookSpecificOutput : null };
}

test('guard hook: off by default, denies a new dependency on Bash and PowerShell when opted in, fails open', () => {
  const add = { tool_name: 'Bash', tool_input: { command: 'npm install left-pad' } };
  assert.equal(guardHook(add).out, null, 'off unless PURITANICAL_GUARD_DEPS=1');
  for (const tool_name of ['Bash', 'PowerShell']) {
    const denied = guardHook({ ...add, tool_name }, { PURITANICAL_GUARD_DEPS: '1' });
    assert.equal(denied.status, 0);
    assert.equal(denied.out.permissionDecision, 'deny');
    assert.match(denied.out.permissionDecisionReason, /left-pad/);
    assert.match(denied.out.permissionDecisionReason, /PURITANICAL_GUARD_DEPS_ALLOW=left-pad/);
    assert.match(denied.out.permissionDecisionReason, /PURITANICAL_GUARD_DEPS=0/);
  }
  const on = { PURITANICAL_GUARD_DEPS: '1' };
  assert.equal(guardHook(add, { ...on, PURITANICAL_GUARD_DEPS_ALLOW: 'Left-Pad, other' }).out, null, 'allow list');
  assert.equal(guardHook(add, { PURITANICAL_GUARD_DEPS: '0' }).out, null, 'off switch');
  assert.equal(guardHook({ ...add, tool_input: { command: 'npm install' } }, on).out, null, 'adds nothing');
  assert.equal(guardHook({ ...add, tool_name: 'Read' }, on).out, null, 'not Bash or PowerShell');
  assert.equal(guardHook({ tool_name: 'Bash' }, on).out, null, 'no command');
  assert.deepEqual(guardHook(null, on, '{not json'), { status: 0, out: null }, 'a hook bug never blocks');
});
