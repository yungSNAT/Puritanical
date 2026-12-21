/* global Buffer, process, require -- Node.js runtime */
// SPDX-License-Identifier: Apache-2.0 AND MIT
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const { spawnSync } = require('node:child_process');
const os = require('node:os');
const path = require('node:path');
const {
  bigOutput, exists, fs, makeDir, makeLink, makeTempDir, readJson, readText, remove, repoPath, runCLI, under, writeJson, writeText,
} = require('./helpers/sandbox');
const NATIVE = require('../bin/lib/native-hooks');
const SETTINGS = require('../bin/lib/settings');

const isPosix = process.platform === 'linux' || process.platform === 'darwin';
const isWin = process.platform === 'win32';

// Test-only filesystem and process helpers with static-analysis annotations
// matching tests/helpers/sandbox.js.
function realPath(p) {
  // nosemgrep -- test-only helper on isolated fixture paths
  return fs.realpathSync(p); // eslint-disable-line security/detect-non-literal-fs-filename -- Test fixture path.
}

function statPath(p) {
  // nosemgrep -- test-only helper on isolated fixture paths
  return fs.statSync(p); // eslint-disable-line security/detect-non-literal-fs-filename -- Test fixture path.
}

function mkPrivateDir(base, prefix) {
  // nosemgrep -- test-only helper on isolated fixture paths
  return fs.mkdtempSync(under(base, prefix)); // eslint-disable-line security/detect-non-literal-fs-filename -- Test fixture path.
}

function copyPath(src, dst) {
  // nosemgrep -- test-only helper on isolated fixture paths
  fs.copyFileSync(src, dst); // eslint-disable-line security/detect-non-literal-fs-filename -- Test fixture path.
}

function chmodPath(p, mode) {
  // nosemgrep -- test-only helper on isolated fixture paths
  fs.chmodSync(p, mode); // eslint-disable-line security/detect-non-literal-fs-filename -- Test fixture path.
}

function sha256File(p) {
  // nosemgrep -- test-only helper on isolated fixture paths
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex'); // eslint-disable-line security/detect-non-literal-fs-filename -- Test fixture path.
}

function execHelper(cmd, args, opts) {
  // nosemgrep: javascript_exec_rule-child-process, javascript.lang.security.detect-child-process.detect-child-process
  return spawnSync(cmd, args, opts); // NOSONAR -- Test harness invokes /bin/sh or Windows powershell.exe on isolated test fixtures.
}

function protectedUnixDir(candidate) {
  if (!candidate) return false;
  try {
    for (let dir = realPath(candidate); ; dir = path.dirname(dir)) {
      const stat = statPath(dir);
      if (!stat.isDirectory() || (stat.uid !== 0 && stat.uid !== process.getuid()) || (stat.mode & 0o022)) return false;
      if (path.dirname(dir) === dir) return true;
    }
  } catch { return false; }
}

function privateUnixFixture(t) {
  const base = [process.cwd(), process.env.XDG_RUNTIME_DIR, under(os.homedir(), '.cache')].find(protectedUnixDir);
  if (!base) { t.skip('needs a private checkout or user runtime/cache directory'); return null; }
  const root = mkPrivateDir(base, '.puritanical-native-');
  t.after(() => remove(root, { recursive: true, force: true }));
  return root;
}

function posixStub(root, name = "native 'tools$path") {
  const file = under(root, name);
  const script = [
    '#!/bin/sh',
    'if ! IFS= read -r input; then',
    '  if [ "$3" = "--antigravity" ]; then printf %s ' + NATIVE.shellArg('{"decision":"allow"}') + '; fi',
    '  exit 0',
    'fi',
    'printf "%s | %s\\n" "$*" "$input"',
    'exit 7',
  ];
  writeText(file, script.join('\n') + '\n', { mode: 0o700 });
  return file;
}

function runPosix(command, env) {
  return execHelper('/bin/sh', ['-c', command], { input: '{}\n', encoding: 'utf8', timeout: 4000, env });
}

function privateWinFixture(t, realBin) {
  for (const base of [process.cwd(), under(os.homedir(), '.cache'), os.tmpdir()]) {
    if (!base || !exists(base)) continue;
    const root = mkPrivateDir(base, '.puritanical-win-native-');
    const probe = under(root, 'puritanical-tools.exe');
    copyPath(realBin, probe);
    try {
      NATIVE.selectedBinary(probe, { sha256: '' });
      t.after(() => remove(root, { recursive: true, force: true }));
      return { root, binCopy: probe };
    } catch {
      remove(root, { recursive: true, force: true });
    }
  }
  t.skip('needs a private Windows user directory without untrusted write ACLs');
  return null;
}

function findRealRustBinary() {
  const explicit = process.env.PURITANICAL_TOOLS_BIN;
  if (explicit && exists(explicit)) return explicit;
  const exe = isWin ? 'puritanical-tools.exe' : 'puritanical-tools';
  for (const candidate of [
    repoPath('tools', 'target', 'release', exe),
    repoPath('tools', 'target', 'debug', exe),
  ]) {
    if (exists(candidate)) return candidate;
  }
  return null;
}

function mockProbeSpawn(cmd, args) {
  if (args[0] === 'hook') {
    const out = args[2] === '--antigravity' ? '{"decision":"allow"}\n' : '';
    return { status: 0, stdout: out, stderr: '' };
  }
  return { status: 1, stdout: '', stderr: 'unexpected ' + cmd };
}

test('selectedBinary validates empty, unsupported, path and SHA-256 constraints across platforms', () => {
  assert.equal(NATIVE.selectedBinary('', { sha256: '' }), '');
  assert.throws(() => NATIVE.selectedBinary('', { sha256: 'a'.repeat(64) }), /requires PURITANICAL_BIN/);
  assert.throws(() => NATIVE.selectedBinary('', { sha256: 'not-hex' }), /64-character hex/);
  assert.equal(NATIVE.selectedBinary('/usr/bin/puritanical-tools', { platform: 'freebsd', sha256: '' }), '');
  assert.throws(() => NATIVE.selectedBinary('relative', { platform: 'linux', sha256: '' }), /absolute executable/);
  assert.throws(() => NATIVE.selectedBinary('/bin/a\nb', { platform: 'linux', sha256: '' }), /control characters/);
  assert.throws(() => NATIVE.selectedBinary('/bin/a\x7fb', { platform: 'linux', sha256: '' }), /control characters/);
  assert.throws(() => NATIVE.selectedBinary('\\\\server\\share\\tool.exe', { platform: 'win32', sha256: '' }), /absolute executable/);
  assert.throws(() => NATIVE.selectedBinary('C:relative.exe', { platform: 'win32', sha256: '' }), /absolute executable/);
});

test('selectedBinary enforces macOS extended ACL and Windows SID ACL + SHA-256 checks', () => {
  const payload = Buffer.from('native-binary-bytes');
  const sha = crypto.createHash('sha256').update(payload).digest('hex');
  const unixStat = (isDir) => ({ isFile: () => !isDir, isDirectory: () => isDir, isSymbolicLink: () => false, uid: 1000, mode: isDir ? 0o755 : 0o700 });

  // macOS: clean ls -lde and default deny ACEs accepted; allow ACEs (even hidden behind '@') and malformed output rejected.
  const macDeps = (lsOut, lsStatus = 0) => ({
    getuid: () => 1000,
    lstatSync: (p) => unixStat(p !== '/Users/dev/bin/puritanical-tools'),
    realpathSync: (p) => p,
    accessSync: () => {},
    openSync: () => 99,
    fstatSync: () => ({ isFile: () => true }),
    readFileSync: () => payload,
    closeSync: () => {},
    spawnSync: (cmd, args) => {
      if (cmd === '/bin/ls') return { status: lsStatus, stdout: typeof lsOut === 'function' ? lsOut(args[1]) : lsOut, stderr: '' };
      return mockProbeSpawn(cmd, args);
    },
  });
  assert.equal(
    NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', {
      platform: 'darwin', sha256: sha, deps: macDeps((p) => `-rwxr-xr-x@ 1 dev staff 0 Jan 1 ${p}\n 0: group:everyone deny delete\n`),
    }),
    '/Users/dev/bin/puritanical-tools',
  );
  assert.throws(
    () => NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', {
      platform: 'darwin', sha256: '', deps: macDeps((p) => `drwxr-xr-x@ 1 dev staff 0 Jan 1 ${p}\n 0: user:other allow add_file\n`),
    }),
    /unsafe owner, permissions or ACL/,
  );
  assert.throws(
    () => NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', {
      platform: 'darwin', sha256: '', deps: macDeps((p) => `drwxr-xr-x+ 1 dev staff 0 Jan 1 ${p}\n 0: group:staff inherited allow write\n`),
    }),
    /unsafe owner, permissions or ACL/,
  );
  assert.throws(
    () => NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', { platform: 'darwin', sha256: '', deps: macDeps('', 1) }),
    /unsafe owner, permissions or ACL/,
  );
  assert.throws(
    () => NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', { platform: 'darwin', sha256: '', deps: macDeps('', 0) }),
    /unsafe owner, permissions or ACL/,
  );
  assert.throws(
    () => NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', {
      platform: 'darwin', sha256: sha, deps: { ...macDeps((p) => `-rwxr-xr-x 1 dev staff 0 Jan 1 ${p}\n`), fstatSync: () => ({ isFile: () => false }) },
    }),
    /expected a regular file/,
  );

  // Windows: PowerShell SID ACL check OK vs rejected + SHA-256 match/mismatch.
  const winBin = 'C:\\Users\\dev\\bin\\puritanical-tools.exe';
  const winDeps = (aclOk) => ({
    env: {},
    lstatSync: () => ({ isFile: () => true, isSymbolicLink: () => false }),
    realpathSync: (p) => p,
    openSync: () => 42,
    fstatSync: () => ({ isFile: () => true }),
    readFileSync: () => payload,
    closeSync: () => {},
    spawnSync: (cmd, args) => {
      if (cmd.toLowerCase().endsWith('powershell.exe')) {
        return aclOk ? { status: 0, stdout: 'OK\r\n', stderr: '' } : { status: 5, stdout: '', stderr: '' };
      }
      return mockProbeSpawn(cmd, args);
    },
  });
  assert.equal(NATIVE.selectedBinary(winBin, { platform: 'win32', sha256: sha, deps: winDeps(true) }), winBin);
  assert.throws(
    () => NATIVE.selectedBinary(winBin, { platform: 'win32', sha256: '0'.repeat(64), deps: winDeps(true) }),
    /SHA-256 digest mismatch/,
  );
  assert.throws(
    () => NATIVE.selectedBinary(winBin, { platform: 'win32', sha256: '', deps: winDeps(false) }),
    /unsafe owner, permissions or ACL/,
  );
  assert.throws(
    () => NATIVE.selectedBinary(winBin, {
      platform: 'win32', sha256: '', deps: { ...winDeps(true), lstatSync: () => ({ isFile: () => true, isSymbolicLink: () => true }) },
    }),
    /final symlink/,
  );
  // Canonical path returned by realpathSync must be re-validated against UNC and control-char bypasses.
  assert.throws(
    () => NATIVE.selectedBinary(winBin, {
      platform: 'win32', sha256: '', deps: { ...winDeps(true), realpathSync: () => '\\\\attacker\\share\\puritanical-tools.exe' },
    }),
    /canonical path/,
  );
  assert.throws(
    () => NATIVE.selectedBinary('/Users/dev/bin/puritanical-tools', {
      platform: 'darwin', sha256: '', deps: { ...macDeps((p) => `-rwxr-xr-x 1 dev staff 0 Jan 1 ${p}\n`), realpathSync: () => '/Users/dev/bad\nline/puritanical-tools' },
    }),
    /canonical path/,
  );
});

test('command builders cover POSIX and Windows Claude/Copilot wrappers and managed replacement', () => {
  const winDst = 'C:\\Users\\dev\\.claude\\puritanical-hooks';
  const winBin = 'C:\\Users\\dev\\bin\\puritanical-tools.exe';
  const winNode = 'C:\\Program Files\\nodejs\\node.exe';
  // psQuote doubles ASCII apostrophe and all 4 Unicode curly single-quote delimiters recognized by PowerShell.
  assert.equal(NATIVE.psQuote("a'b\u2018c\u2019d\u201Ae\u201Bf"), "'a''b\u2018\u2018c\u2019\u2019d\u201A\u201Ae\u201B\u201Bf'");
  const winPreLegacy = NATIVE.claudeCommandSpec('run', { nativeBin: '', hooksDst: winDst, node: winNode, isWin: true, psHost: 'pwsh' });
  assert.equal(winPreLegacy.replaceCommand, undefined);
  const winPreRollback = NATIVE.claudeCommandSpec('run', { nativeBin: '', hooksDst: winDst, node: winNode, isWin: true, psHost: 'pwsh', force: true });
  assert.equal(typeof winPreRollback.replaceCommand, 'function');
  assert.match(winPreLegacy.command, /^pwsh -NoProfile -ExecutionPolicy Bypass -EncodedCommand /);
  const winPre = NATIVE.claudeCommandSpec('run', { nativeBin: winBin, hooksDst: winDst, node: winNode, isWin: true, psHost: 'powershell' });
  const winPost = NATIVE.claudeCommandSpec('compress-output', { nativeBin: winBin, hooksDst: winDst, node: winNode, isWin: true, psHost: 'pwsh' });
  assert.equal(winPre.replaceCommand(winPreLegacy.command), true);
  assert.equal(winPre.replaceCommand(winPre.command), true);
  assert.equal(winPre.replaceCommand('echo custom'), false);
  assert.equal(winPre.replaceCommand(null), false);
  const oldWinNodePost = `"C:\\OldNode\\node.exe" "${under(winDst, 'puritanical-compress-output.js')}"`;
  assert.equal(winPost.replaceCommand(oldWinNodePost), true);
  assert.equal(winPost.replaceCommand(winPost.command), true);

  const posixDst = '/home/dev/.claude/puritanical-hooks';
  const posixBin = '/home/dev/bin/puritanical-tools';
  const posixPost = NATIVE.claudeCommandSpec('compress-output', {
    nativeBin: posixBin, hooksDst: posixDst, node: '/usr/bin/node', isWin: false, psHost: 'powershell',
  });
  assert.equal(posixPost.replaceCommand(`"/usr/local/bin/node" "${under(posixDst, 'puritanical-compress-output.js')}"`), true);
  assert.equal(posixPost.replaceCommand(posixPost.command), true);
  assert.equal(posixPost.replaceCommand('echo custom'), false);

  const cpWin = NATIVE.copilotCommands(under(winDst, 'puritanical-compress-output.js'), winBin, 'win32');
  assert.match(cpWin.bash, /^node "/);
  assert.match(cpWin.powershell, /ReparsePoint/);
  const cpLinux = NATIVE.copilotCommands('/home/dev/hook.js', posixBin, 'linux');
  assert.match(cpLinux.bash, /^if \[ -f /);
  assert.match(cpLinux.powershell, /^node "/);

  // SETTINGS.addCommandHook replaceCommand tolerates malformed entries and preserves custom hooks.
  const s = { hooks: { PostToolUse: [{ hooks: null }, { hooks: [{ type: 'prompt', prompt: 'keep' }, { type: 'command', command: oldWinNodePost }] }] } };
  assert.equal(SETTINGS.addCommandHook(s, 'PostToolUse', { ...winPost, marker: 'puritanical-compress-output' }), false);
  assert.equal(s.hooks.PostToolUse[1].hooks[1].command, winPost.command);
  assert.equal(SETTINGS.removeHooks(s, 'puritanical-'), 1);
  assert.equal(s.hooks.PostToolUse[0].hooks[0].prompt, 'keep');
});

test('POSIX live checks: absolute executable paths, SHA-256, protocol probe and permissions', { skip: !isPosix }, (t) => {
  const root = privateUnixFixture(t);
  if (!root) return;
  const binary = posixStub(root);
  const sha = sha256File(binary);
  assert.equal(NATIVE.selectedBinary(binary, { sha256: sha }), realPath(binary));
  assert.throws(() => NATIVE.selectedBinary(binary, { sha256: 'f'.repeat(64) }), /SHA-256 digest mismatch/);
  assert.throws(() => NATIVE.selectedBinary(root, { sha256: '' }), /regular file/);
  assert.throws(() => NATIVE.selectedBinary(under(root, 'missing'), { sha256: '' }), /Cannot use/);
  const link = under(root, 'link');
  makeLink(binary, link);
  assert.throws(() => NATIVE.selectedBinary(link, { sha256: '' }), /final symlink/);
  const bad = under(root, 'bad');
  writeText(bad, '#!/bin/sh\nexit 0\n', { mode: 0o700 });
  assert.throws(() => NATIVE.selectedBinary(bad, { sha256: '' }), /native hook run --antigravity/);
  writeText(bad, '#!/bin/sh\nexec /bin/sleep 10\n');
  assert.throws(() => NATIVE.selectedBinary(bad, { sha256: '' }), /native hook compress-output/);
  chmodPath(root, 0o1777);
  try { assert.throws(() => NATIVE.selectedBinary(binary, { sha256: '' }), /unsafe owner, permissions or ACL/); }
  finally { chmodPath(root, 0o700); }
  chmodPath(binary, 0o777);
  assert.throws(() => NATIVE.selectedBinary(binary, { sha256: '' }), /unsafe owner, permissions or ACL/);
});

test('POSIX native execution owns exit status and missing, linked or non-executable paths fall back', { skip: !isPosix }, (t) => {
  const root = privateUnixFixture(t);
  if (!root) return;
  const binary = posixStub(root);
  const command = NATIVE.nativeOrJs(binary, ['run', '--antigravity'], "printf 'JS'");
  const native = runPosix(command);
  assert.equal(native.status, 7);
  assert.equal(native.stdout, 'hook run --antigravity | {}\n');
  writeText(binary, '#!/bin/sh\nkill -TERM $$\n');
  assert.equal(runPosix(command).signal, 'SIGTERM');
  chmodPath(binary, 0o600);
  assert.equal(runPosix(command).stdout, 'JS');
  remove(binary);
  assert.equal(runPosix(command).stdout, 'JS');
  const replacement = posixStub(root, 'replacement');
  makeLink(replacement, binary);
  assert.equal(runPosix(command).stdout, 'JS');
});

test('POSIX standalone Claude, Copilot and Antigravity wire native hooks, upgrade and uninstall cleanly', { skip: !isPosix }, (t) => {
  const root = privateUnixFixture(t);
  if (!root) return;
  const cfg = under(root, "Claude 'config$path");
  const emptyPath = under(root, 'path');
  makeDir(cfg);
  makeDir(emptyPath);
  makeLink(process.execPath, under(emptyPath, 'node'));
  const binary = posixStub(root);
  const binaryV2 = posixStub(root, 'native-v2');
  const env = {
    HOME: root, USERPROFILE: root, PATH: emptyPath, PURITANICAL_HOME: root,
    CLAUDE_CONFIG_DIR: cfg, COPILOT_HOME: under(root, 'copilot'),
  };
  const settings = under(cfg, 'settings.json');
  const copilot = under(env.COPILOT_HOME, 'hooks', 'puritanical.json');
  const customCopilot = under(env.COPILOT_HOME, 'hooks', 'personal.json');
  const antigravity = under(root, '.gemini', 'config', 'hooks.json');
  const custom = { type: 'command', command: 'echo keep this custom hook' };
  const personal = { PreToolUse: [{ matcher: 'run_command', hooks: [custom] }] };
  makeDir(path.dirname(copilot), { recursive: true });
  makeDir(path.dirname(antigravity), { recursive: true });
  writeJson(customCopilot, { version: 1 });
  writeJson(antigravity, { personal });
  writeJson(settings, { hooks: { PostToolUse: [{ hooks: [custom] }] } });
  const baseArgs = ['--only', 'claude', '--only', 'copilot-cli', '--only', 'antigravity', '--config-dir', cfg];
  const args = [...baseArgs, '--force'];
  assert.equal(runCLI(args, { cwd: root, env }).status, 0);
  const migrated = readJson(settings);
  migrated.hooks.PreToolUse[0].hooks[0].command = migrated.hooks.PreToolUse[0].hooks[0].command
    .replace(process.execPath, '/old/node-install/bin/node');
  writeJson(settings, migrated);
  const previous = readText(settings);
  const unavailable = { ...env, PURITANICAL_BIN: under(root, 'missing') };
  assert.equal(runCLI(args, { cwd: root, env: unavailable }).status, 2);
  assert.equal(readText(settings), previous);
  assert.equal(runCLI(['--only', 'cursor'], { cwd: root, env: unavailable }).status, 0);
  // Repeat install with PURITANICAL_BIN upgrades Claude, Copilot CLI and Antigravity even without --force.
  const requested = { ...env, PURITANICAL_BIN: binary };
  assert.equal(runCLI(baseArgs, { cwd: root, env: requested }).status, 0);
  const wired = readJson(settings).hooks;
  assert.deepEqual(wired.PostToolUse[0].hooks, [custom]);
  const post = wired.PostToolUse[1].hooks[0].command;
  const pre = wired.PreToolUse[0].hooks[0].command;
  const cp = readJson(copilot).hooks.postToolUse[0];
  const ag = readJson(antigravity).puritanical.PreToolUse[0].hooks[0].command;
  assert.equal(runPosix(post, env).stdout, 'hook compress-output | {}\n');
  assert.equal(runPosix(pre, env).stdout, 'hook run | {}\n');
  assert.equal(runPosix(cp.bash, env).stdout, 'hook compress-output | {}\n');
  assert.match(cp.powershell, /^node /);
  assert.equal(runPosix(ag, env).stdout, 'hook run --antigravity | {}\n');
  // Upgrade to a second native binary replaces managed commands without duplicating entries.
  const upgradedEnv = { ...env, PURITANICAL_BIN: binaryV2 };
  assert.equal(runCLI(args, { cwd: root, env: upgradedEnv }).status, 0);
  const upgraded = readJson(settings).hooks;
  assert.equal(upgraded.PostToolUse.length, 2);
  assert.ok(upgraded.PostToolUse[1].hooks[0].command.includes('native-v2'));
  remove(binaryV2);
  assert.equal(runPosix(upgraded.PostToolUse[1].hooks[0].command, env).status, 0);
  assert.equal(runPosix(readJson(copilot).hooks.postToolUse[0].bash, env).status, 0);
  assert.equal(runPosix(readJson(antigravity).puritanical.PreToolUse[0].hooks[0].command, env).status, 0);
  // --force without PURITANICAL_BIN rolls Claude, Copilot CLI and Antigravity back to JS while keeping custom hooks.
  assert.equal(runCLI(args, { cwd: root, env }).status, 0);
  const rolledBack = readJson(settings).hooks;
  assert.deepEqual(rolledBack.PostToolUse[0].hooks, [custom]);
  assert.doesNotMatch(rolledBack.PostToolUse[1].hooks[0].command, /native-v2/);
  assert.doesNotMatch(rolledBack.PreToolUse[0].hooks[0].command, /native-v2/);
  assert.match(readJson(copilot).hooks.postToolUse[0].bash, /^node /);
  assert.match(readJson(antigravity).puritanical.PreToolUse[0].hooks[0].command, /^node /);
  assert.equal(runCLI(['--uninstall', ...args], { cwd: root, env }).status, 0);
  assert.deepEqual(readJson(settings).hooks, { PostToolUse: [{ hooks: [custom] }] });
  assert.deepEqual(readJson(antigravity), { personal });
  assert.equal(exists(copilot), false);
  assert.deepEqual(readJson(customCopilot), { version: 1 });
});

test('Windows live wiring: real native binary validates ACL/SHA-256, executes hooks, falls back and uninstalls cleanly', { skip: !isWin }, (t) => {
  const realBin = findRealRustBinary();
  if (!realBin) { t.skip('no compiled puritanical-tools.exe available'); return; }
  const fixture = privateWinFixture(t, realBin);
  if (!fixture) return;
  const { root, binCopy } = fixture;
  const psExe = under(process.env.SystemRoot || 'C:\\Windows', 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const sha = sha256File(binCopy);
  assert.equal(NATIVE.selectedBinary(binCopy, { sha256: sha }), realPath(binCopy));
  assert.throws(() => NATIVE.selectedBinary(binCopy, { sha256: '0'.repeat(64) }), /SHA-256 digest mismatch/);

  // Directory junction: rejected as final path; ancestor junction resolves canonically; untrusted write ACE rejected.
  const juncSafe = under(root, 'junc-safe');
  makeLink(root, juncSafe, 'junction');
  assert.throws(() => NATIVE.selectedBinary(juncSafe, { sha256: '' }), /final symlink/);
  assert.equal(NATIVE.selectedBinary(under(juncSafe, 'puritanical-tools.exe'), { sha256: sha }), realPath(binCopy));
  const unsafeDir = under(root, 'unsafe-acl');
  makeDir(unsafeDir);
  const unsafeBin = under(unsafeDir, 'puritanical-tools.exe');
  copyPath(binCopy, unsafeBin);
  const grantScript = [
    '$acl = Get-Acl -LiteralPath $env:PURITANICAL_UNSAFE_DIR',
    '$sid = New-Object Security.Principal.SecurityIdentifier("S-1-5-32-545")',
    '$rule = New-Object Security.AccessControl.FileSystemAccessRule($sid, "WriteData", "ContainerInherit,ObjectInherit", "None", "Allow")',
    '$acl.AddAccessRule($rule)',
    'Set-Acl -LiteralPath $env:PURITANICAL_UNSAFE_DIR -AclObject $acl',
  ].join('\n');
  const grantRes = execHelper(psExe, ['-NoProfile', '-EncodedCommand', Buffer.from(grantScript, 'utf16le').toString('base64')], {
    encoding: 'utf8', timeout: 20000, env: { ...process.env, PURITANICAL_UNSAFE_DIR: unsafeDir },
  });
  assert.equal(grantRes.status, 0);
  assert.throws(() => NATIVE.selectedBinary(unsafeBin, { sha256: '' }), /unsafe owner, permissions or ACL/);
  const juncUnsafe = under(root, 'junc-unsafe');
  makeLink(unsafeDir, juncUnsafe, 'junction');
  assert.throws(() => NATIVE.selectedBinary(under(juncUnsafe, 'puritanical-tools.exe'), { sha256: '' }), /unsafe owner, permissions or ACL/);

  // Unicode curly single-quote in psQuote must never break out in PowerShell.
  const quotedEvil = NATIVE.psQuote('O\u2019; Write-Output INJECTED; #');
  const quoteRes = execHelper(psExe, ['-NoProfile', '-EncodedCommand', Buffer.from(`Write-Output ${quotedEvil}`, 'utf16le').toString('base64')], {
    encoding: 'utf8', timeout: 20000,
  });
  assert.equal(quoteRes.status, 0);
  assert.equal(quoteRes.stdout.trim(), 'O\u2019; Write-Output INJECTED; #');

  const cfg = under(root, 'claude');
  const copilotHome = under(root, 'copilot');
  const emptyPath = under(root, 'empty');
  makeDir(cfg);
  makeDir(copilotHome);
  makeDir(emptyPath);
  const settings = under(cfg, 'settings.json');
  const custom = { type: 'command', command: 'echo keep-win-custom' };
  writeJson(settings, { hooks: { PostToolUse: [{ hooks: [custom] }] } });
  const env = {
    ...process.env,
    HOME: root, USERPROFILE: root, PURITANICAL_HOME: root, CLAUDE_CONFIG_DIR: cfg,
    COPILOT_HOME: copilotHome, PURITANICAL_BIN: binCopy, PURITANICAL_BIN_SHA256: sha,
  };
  const args = ['--only', 'claude', '--only', 'copilot-cli', '--config-dir', cfg, '--force'];
  assert.equal(runCLI(args, { cwd: root, env: { ...env, PATH: emptyPath } }).status, 0);
  const wired = readJson(settings).hooks;
  assert.deepEqual(wired.PostToolUse[0].hooks, [custom]);
  const postCmd = wired.PostToolUse[1].hooks[0].command;
  const preCmd = wired.PreToolUse[0].hooks[0].command;
  assert.match(postCmd, /-EncodedCommand /);
  assert.match(preCmd, /-EncodedCommand /);
  const cp = readJson(under(copilotHome, 'hooks', 'puritanical.json')).hooks.postToolUse[0];
  assert.match(cp.powershell, /ReparsePoint/);

  // Non-zero native exit owns the status and must never retry through the JS fallback.
  const sentinelJs = under(root, 'sentinel.js');
  writeText(sentinelJs, 'process.stdout.write("RETRIED_JS");\n');
  const noRetryScript = NATIVE.nativeOrJsPsInline(binCopy, ['no-such-hook'], sentinelJs, process.execPath);
  const noRetryRes = execHelper(psExe, ['-NoProfile', '-EncodedCommand', Buffer.from(noRetryScript, 'utf16le').toString('base64')], {
    input: '', encoding: 'utf8', timeout: 20000, env,
  });
  assert.notEqual(noRetryRes.status, 0);
  assert.doesNotMatch(noRetryRes.stdout, /RETRIED_JS/);

  // Execute the wired Windows Copilot CLI PowerShell native hook end-to-end.
  const cpPayload = JSON.stringify({
    toolName: 'bash',
    toolArgs: { command: 'echo copilot' },
    toolResult: { resultType: 'success', textResultForLlm: bigOutput(400, 'cp-win') },
  });
  const cpRes = execHelper(psExe, ['-NoProfile', '-EncodedCommand', Buffer.from(cp.powershell, 'utf16le').toString('base64')], {
    input: cpPayload, encoding: 'utf8', timeout: 20000, env,
  });
  assert.equal(cpRes.status, 0);
  assert.match(cpRes.stdout, /modifiedResult/);

  // Execute the wired Windows PreToolUse native command with PURITANICAL_GUARD_DEPS=1.
  const preB64 = preCmd.match(/-EncodedCommand\s+([A-Za-z0-9+/=]+)/)[1];
  const postB64 = postCmd.match(/-EncodedCommand\s+([A-Za-z0-9+/=]+)/)[1];
  const denyPayload = JSON.stringify({ tool_name: 'Bash', tool_input: { command: 'npm install lodash' } });
  const preRes = execHelper(psExe, ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', preB64], {
    input: denyPayload, encoding: 'utf8', timeout: 20000, env: { ...env, PURITANICAL_GUARD_DEPS: '1' },
  });
  assert.equal(preRes.status, 0);
  assert.match(preRes.stdout, /"permissionDecision":"deny"/);

  // Execute wired Windows PostToolUse native command on large UTF-8 output and confirm statusline reads savings.
  writeText(under(cfg, '.puritanical-active'), 'on\n');
  const bigPayload = JSON.stringify({
    tool_name: 'Bash',
    tool_input: { command: 'echo build' },
    tool_response: { stdout: bigOutput(400, 'win-utf8-\u2713') },
  });
  const postRes = execHelper(psExe, ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', postB64], {
    input: bigPayload, encoding: 'utf8', timeout: 20000, env,
  });
  assert.equal(postRes.status, 0);
  assert.match(postRes.stdout, /updatedToolOutput/);
  assert.match(postRes.stdout, /win-utf8-\u2713/);
  const stats = readJson(under(cfg, '.puritanical-compress-stats.json'));
  assert.ok(stats.events >= 1 && stats.savedChars > 0);
  const slRes = execHelper(psExe, ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', under(cfg, 'puritanical-hooks', 'puritanical-statusline.ps1')], {
    input: '', encoding: 'utf8', timeout: 20000, env,
  });
  assert.equal(slRes.status, 0);
  assert.match(slRes.stdout, /\[PURITANICAL\]/);

  // Removing the native binary falls back cleanly to the bundled JS hooks.
  remove(binCopy);
  const fallbackPre = execHelper(psExe, ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', preB64], {
    input: denyPayload, encoding: 'utf8', timeout: 20000, env: { ...env, PURITANICAL_GUARD_DEPS: '1' },
  });
  assert.equal(fallbackPre.status, 0);
  assert.match(fallbackPre.stdout, /"permissionDecision":"deny"/);
  const fallbackPost = execHelper(psExe, ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', postB64], {
    input: bigPayload, encoding: 'utf8', timeout: 20000, env,
  });
  assert.equal(fallbackPost.status, 0);
  assert.match(fallbackPost.stdout, /updatedToolOutput/);

  // Uninstall removes managed Windows native hooks while keeping custom entries.
  assert.equal(runCLI(['--uninstall', ...args], { cwd: root, env: { ...env, PATH: emptyPath } }).status, 0);
  assert.deepEqual(readJson(settings).hooks, { PostToolUse: [{ hooks: [custom] }] });
  assert.equal(exists(under(copilotHome, 'hooks', 'puritanical.json')), false);
});

test('installer CLI validates PURITANICAL_BIN on every platform before modifying settings', (t) => {
  const root = makeTempDir('puritanical-cli-bin-');
  t.after(() => remove(root, { recursive: true, force: true }));
  const cfg = under(root, 'claude');
  const proj = under(root, 'proj');
  makeDir(cfg);
  makeDir(proj);
  const settings = under(cfg, 'settings.json');
  writeJson(settings, { keep: true });
  const env = {
    HOME: root, USERPROFILE: root, PATH: '', PURITANICAL_HOME: root,
    CLAUDE_CONFIG_DIR: cfg, COPILOT_HOME: under(root, 'copilot'),
    PURITANICAL_BIN: 'relative/puritanical-tools',
  };
  const rejected = runCLI(['--only', 'claude', '--config-dir', cfg, '--force'], { cwd: proj, env });
  assert.equal(rejected.status, 2);
  assert.match(rejected.out, /absolute executable/);
  assert.deepEqual(readJson(settings), { keep: true });

  const cursor = runCLI(['--only', 'cursor'], { cwd: proj, env });
  assert.equal(cursor.status, 0);
  assert.ok(exists(under(proj, '.cursor', 'rules', 'puritanical.mdc')));
});
