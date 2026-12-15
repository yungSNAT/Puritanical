/* global Buffer, module, process, require -- Node.js runtime */
// SPDX-License-Identifier: Apache-2.0 AND MIT
// Explicit trusted local native binary validation (Linux, macOS, Windows) and
// shell/PowerShell hook command wrappers with thin JS fallback.

'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const HOOK_PROBES = [
  [['compress-output'], ''],
  [['run'], ''],
  [['run', '--antigravity'], '{"decision":"allow"}'],
];

const WIN_ACL_SCRIPT = [
  '$ErrorActionPreference = "Stop"',
  '$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value',
  '$sysTrusted = @("S-1-5-18", "S-1-5-32-544", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464")',
  '$trusted = @($me) + $sysTrusted',
  '$p = $env:PURITANICAL_CHECK_PATH',
  '$root = [IO.Path]::GetPathRoot($p)',
  '$cur = $p; $depth = 0; $prevOwner = ""',
  'while ($cur) {',
  '  $item = Get-Item -LiteralPath $cur -Force',
  '  if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { exit 3 }',
  '  $acl = Get-Acl -LiteralPath $cur',
  '  $owner = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value',
  '  if ($trusted -notcontains $owner) { exit 4 }',
  '  $isRoot = ($cur -eq $root) -and ($depth -ge 2) -and ($sysTrusted -contains $prevOwner)',
  '  $mask = if ($isRoot) { 0x500D0152 } else { 0x500D0156 }',
  '  foreach ($r in $acl.Access) {',
  '    if ($r.AccessControlType -ne [Security.AccessControl.AccessControlType]::Allow) { continue }',
  '    if ($r.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly) { continue }',
  '    $sid = $r.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value',
  '    if ($trusted -contains $sid) { continue }',
  '    if (([int]$r.FileSystemRights -band $mask) -ne 0) { exit 5 }',
  '  }',
  '  $parent = Split-Path -Parent $cur',
  '  if (-not $parent -or $parent -eq $cur) { break }',
  '  $prevOwner = $owner; $cur = $parent; $depth++',
  '}',
  'Write-Output "OK"',
].join('\n');

function hasControlChar(value) {
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return true;
  }
  return false;
}

function isValidAbsolutePath(file, platform) {
  if (typeof file !== 'string' || !file || hasControlChar(file)) return false;
  if (platform === 'win32') {
    return /^[A-Za-z]:[\\/]/.test(file) && !file.startsWith('\\\\') && !file.startsWith('//');
  }
  return path.posix.isAbsolute(file);
}

function parseSha256(raw) {
  if (!raw) return '';
  const digest = String(raw).trim().toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(digest)) {
    throw new Error('PURITANICAL_BIN_SHA256 must be a 64-character hex SHA-256 digest');
  }
  return digest;
}

function privateUnixPath(file, deps) {
  const uid = deps.getuid();
  const own = (stat) => stat.uid === uid || stat.uid === 0;
  const stat = deps.lstatSync(file);
  if (!stat.isFile() || !own(stat) || (stat.mode & 0o022)) return false;
  for (let dir = deps.dirname(file); ; dir = deps.dirname(dir)) {
    const parent = deps.lstatSync(dir);
    // Reject even sticky shared directories because an unrelated user could
    // recreate a vacated path after the installer has stored it.
    if (!parent.isDirectory() || !own(parent) || (parent.mode & 0o022)) return false;
    if (deps.dirname(dir) === dir) return true;
  }
}

// On Linux, POSIX.1e ACL_MASK maps to st_mode group bits, so (mode & 0o022) === 0
// already bounds effective ACL writes. macOS NFSv4 ACLs bypass POSIX mode bits and
// `@` xattrs hide `+` in `ls -ld`, so macOS must inspect `ls -lde` ACE lines directly.
function macHasSafeAcl(file, deps) {
  for (let cur = file; ; cur = deps.dirname(cur)) {
    const res = deps.spawnSync('/bin/ls', ['-lde', cur], {
      encoding: 'utf8', timeout: 2000, maxBuffer: 16384, killSignal: 'SIGKILL',
    });
    if (res.error || res.status !== 0) return false;
    const lines = String(res.stdout || '').trim().split(/\r?\n/).filter(Boolean);
    const mode = (lines[0] || '').split(/\s+/)[0] || '';
    if (!lines.length || !/^[-d][rwxstST-]{9}[@+]?$/.test(mode)) return false;
    // Allow only explicit deny ACEs (such as Apple's default `0: group:everyone deny delete`);
    // reject any allow ACE or unexpected line.
    if (lines.slice(1).some((line) => !/^\s?\d+: \S+(?: inherited)? deny [a-z_,]+$/.test(line))) {
      return false;
    }
    if (deps.dirname(cur) === cur) return true;
  }
}

function windowsPowerShellExe(env) {
  const root = env.SystemRoot || 'C:\\Windows';
  return path.win32.join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
}

function privateWindowsPath(file, deps) {
  const encoded = Buffer.from(WIN_ACL_SCRIPT, 'utf16le').toString('base64');
  const res = deps.spawnSync(deps.psExe(), ['-NoProfile', '-EncodedCommand', encoded], {
    encoding: 'utf8',
    timeout: 10000,
    maxBuffer: 16384,
    killSignal: 'SIGKILL',
    windowsHide: true,
    env: { ...deps.env, PURITANICAL_CHECK_PATH: file },
  });
  return !res.error && res.status === 0 && String(res.stdout || '').trim() === 'OK';
}

function verifyPathSafety(file, platform, deps) {
  if (platform === 'win32') return privateWindowsPath(file, deps);
  if (!privateUnixPath(file, deps)) return false;
  return platform !== 'darwin' || macHasSafeAcl(file, deps);
}

function verifySha256(file, expectedHex, deps) {
  if (!expectedHex) return;
  const flags = fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0);
  const fd = deps.openSync(file, flags);
  try {
    if (!deps.fstatSync(fd).isFile()) throw new Error('expected a regular file');
    const actual = crypto.createHash('sha256').update(deps.readFileSync(fd)).digest('hex');
    if (!crypto.timingSafeEqual(Buffer.from(actual, 'hex'), Buffer.from(expectedHex, 'hex'))) {
      throw new Error('SHA-256 digest mismatch');
    }
  } finally {
    deps.closeSync(fd);
  }
}

function probeProtocol(resolved, deps) {
  // Probing validates hook subcommand compatibility after path and optional SHA-256 checks.
  for (const [args, expected] of HOOK_PROBES) {
    const probe = deps.spawnSync(resolved, ['hook', ...args], {
      encoding: 'utf8', input: '', timeout: 2000, maxBuffer: 16384, killSignal: 'SIGKILL', windowsHide: true,
    });
    if (probe.error || probe.status !== 0 || probe.stderr !== '' || probe.stdout.trim() !== expected) {
      throw new Error('PURITANICAL_BIN does not support native hook ' + args.join(' '));
    }
  }
}

function defaultDeps(platform) {
  const pathMod = platform === 'win32' ? path.win32 : path.posix;
  return {
    env: process.env,
    getuid: () => process.getuid(),
    dirname: (p) => pathMod.dirname(p),
    psExe: () => windowsPowerShellExe(process.env),
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Validating explicit user-selected PURITANICAL_BIN path.
    lstatSync: (p) => fs.lstatSync(p), // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Canonicalizing explicit user-selected PURITANICAL_BIN path.
    realpathSync: (p) => fs.realpathSync(p), // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Checking execute bit on validated PURITANICAL_BIN path.
    accessSync: (p, m) => fs.accessSync(p, m), // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Opening validated PURITANICAL_BIN for descriptor-bound SHA-256 verification.
    openSync: (p, f) => fs.openSync(p, f), // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    fstatSync: (fd) => fs.fstatSync(fd),
    // eslint-disable-next-line security/detect-non-literal-fs-filename -- Reading from already-opened descriptor for SHA-256 check.
    readFileSync: (fd) => fs.readFileSync(fd), // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    closeSync: (fd) => fs.closeSync(fd),
    // nosemgrep: javascript_exec_rule-child-process, javascript.lang.security.detect-child-process.detect-child-process
    spawnSync: (cmd, args, opts) => spawnSync(cmd, args, opts), // NOSONAR -- Invokes fixed OS ACL tools or the verified user-selected binary with shell disabled.
  };
}

function selectedBinary(input = process.env.PURITANICAL_BIN, options = {}) {
  const platform = options.platform || process.platform;
  const expectedSha = parseSha256(options.sha256 !== undefined ? options.sha256 : process.env.PURITANICAL_BIN_SHA256);
  if (!input) {
    if (expectedSha) throw new Error('PURITANICAL_BIN_SHA256 requires PURITANICAL_BIN');
    return '';
  }
  if (!['linux', 'darwin', 'win32'].includes(platform)) return '';
  if (!isValidAbsolutePath(input, platform)) {
    throw new Error('PURITANICAL_BIN must be an absolute executable path without control characters');
  }
  const deps = { ...defaultDeps(platform), ...options.deps };
  let resolved;
  try {
    const initial = deps.lstatSync(input);
    if (!initial.isFile() || initial.isSymbolicLink()) {
      throw new Error('expected a regular file without a final symlink');
    }
    resolved = deps.realpathSync(input);
    if (!isValidAbsolutePath(resolved, platform)) {
      throw new Error('canonical path is not a valid local absolute path');
    }
    if (!verifyPathSafety(resolved, platform, deps)) {
      throw new Error('the path has an unsafe owner, permissions or ACL');
    }
    if (platform !== 'win32') deps.accessSync(resolved, fs.constants.X_OK);
    verifySha256(resolved, expectedSha, deps);
  } catch (error) {
    throw new Error('Cannot use PURITANICAL_BIN: ' + error.message);
  }
  probeProtocol(resolved, deps);
  return resolved;
}

const shellArg = (value) => "'" + value.replace(/'/g, "'\\''") + "'";
// PowerShell 5.1 and pwsh treat ASCII apostrophe plus U+2018..U+201B as single-quote delimiters.
const psQuote = (value) => "'" + value.replace(/['\u2018\u2019\u201A\u201B]/g, '$&$&') + "'";

function nativeOrJs(binary, args, fallback) {
  const bin = shellArg(binary);
  return 'if [ -f ' + bin + ' ] && [ ! -L ' + bin + ' ] && [ -x ' + bin + ' ]; then exec '
    + bin + ' hook ' + args.map(shellArg).join(' ') + '; else exec ' + fallback + '; fi';
}

function psNativeGuard(binary, body, fallback) {
  return `$b = ${psQuote(binary)}; `
    + '$i = Get-Item -LiteralPath $b -Force -ErrorAction SilentlyContinue; '
    + `if ($i -and -not $i.PSIsContainer -and -not ($i.Attributes -band [IO.FileAttributes]::ReparsePoint)) { ${body} }; `
    + fallback;
}

function encodePsCommand(psHost, script) {
  return `${psHost} -NoProfile -ExecutionPolicy Bypass -EncodedCommand ${Buffer.from(script, 'utf16le').toString('base64')}`;
}

const PS_EXIT = 'exit $(if ($null -eq $LASTEXITCODE) { 1 } else { $LASTEXITCODE })';

function nativeOrJsPsInline(binary, args, fallbackScript, nodeExe = 'node') {
  const hookArgs = args.map(psQuote).join(' ');
  const nodeCall = nodeExe === 'node' ? 'node' : psQuote(nodeExe);
  return psNativeGuard(
    binary,
    `& $b hook ${hookArgs}; ${PS_EXIT}`,
    `& ${nodeCall} ${psQuote(fallbackScript)}; ${PS_EXIT}`,
  );
}

function nativeOrJsPsRunGuard(binary, ps1Path) {
  const body = "$g = if (Test-Path Env:PURITANICAL_GUARD_DEPS) { $env:PURITANICAL_GUARD_DEPS } else { $env:CHISLE_GUARD_DEPS }; "
    + `if ($g -eq '1') { & $b hook 'run'; ${PS_EXIT} }; exit 0`;
  return psNativeGuard(binary, body, `& ${psQuote(ps1Path)}; ${PS_EXIT}`);
}

function claudeCommandSpec(kind, { nativeBin, hooksDst, node, isWin, psHost, force = false }) {
  const isRun = kind === 'run';
  const jsFile = isRun ? 'puritanical-run.js' : 'puritanical-compress-output.js';
  const jsPath = path.join(hooksDst, jsFile); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  const ps1Path = path.join(hooksDst, 'puritanical-run.ps1'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  const legacyCmd = isRun && isWin
    ? encodePsCommand(psHost, `& ${psQuote(ps1Path)}`)
    : `"${node}" "${jsPath}"`;
  const legacySuffix = ' "' + jsPath + '"';
  const managedFile = isRun && isWin ? ps1Path : jsPath;
  const replaceCommand = (existing) => isManagedClaudeCommand(existing, legacyCmd, legacySuffix, managedFile, isWin);
  if (!nativeBin) return force ? { command: legacyCmd, replaceCommand } : { command: legacyCmd };
  const command = isWin
    ? encodePsCommand(psHost, isRun
      ? nativeOrJsPsRunGuard(nativeBin, ps1Path)
      : nativeOrJsPsInline(nativeBin, ['compress-output'], jsPath, node))
    : nativeOrJs(nativeBin, [kind], shellArg(node) + ' ' + shellArg(jsPath));
  return { command, replaceCommand };
}

function isManagedClaudeCommand(existing, legacyCmd, legacySuffix, managedFile, isWin) {
  if (typeof existing !== 'string') return false;
  if (existing === legacyCmd) return true;
  if (isWin) {
    if (existing.endsWith(legacySuffix) && /^"[A-Za-z]:\\[^"\r\n]*\\node(?:\.exe)?"$/i.test(existing.slice(0, -legacySuffix.length))) {
      return true;
    }
    const m = existing.match(/^(?:pwsh|powershell)\s+-NoProfile\s+-ExecutionPolicy\s+Bypass\s+-EncodedCommand\s+([A-Za-z0-9+/=]+)$/i);
    if (!m) return false;
    const decoded = Buffer.from(m[1], 'base64').toString('utf16le');
    return decoded.includes(psQuote(managedFile)) && (decoded.startsWith('& ') || decoded.startsWith('$b = '));
  }
  if (existing.endsWith(legacySuffix) && /^"\/[^"\r\n]*\/node(?:js)?"$/.test(existing.slice(0, -legacySuffix.length))) {
    return true;
  }
  return existing.startsWith('if [ -f ') && existing.includes(' hook ') && existing.includes(shellArg(managedFile)) && existing.endsWith('; fi');
}

function copilotCommands(hookPath, nativeBin, platform = process.platform) {
  const jsFallback = 'node "' + hookPath + '"';
  const bash = nativeBin && platform !== 'win32'
    ? nativeOrJs(nativeBin, ['compress-output'], 'node ' + shellArg(hookPath))
    : jsFallback;
  const powershell = nativeBin && platform === 'win32'
    ? nativeOrJsPsInline(nativeBin, ['compress-output'], hookPath)
    : jsFallback;
  return { bash, powershell };
}

module.exports = {
  selectedBinary,
  shellArg,
  psQuote,
  nativeOrJs,
  nativeOrJsPsInline,
  nativeOrJsPsRunGuard,
  encodePsCommand,
  claudeCommandSpec,
  copilotCommands,
};
