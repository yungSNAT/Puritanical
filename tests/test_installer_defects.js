#!/usr/bin/env node
/* global process, require -- Node.js runtime */
// Regression tests for installer defects: fenced-block removal spacing, Gemini
// extension matching, non-command hooks, install ordering, MCP server launch
// quoting and --update over edited project rules.
// Run: node --test tests/test_installer_defects.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const isolateWorkingDirectory = require('./fixtures/working-directory');
const {
  exists, makeDir, readText, repoPath, runCLI: execCLI, under, writeText,
} = require('./helpers/sandbox');

const FENCE = require('../bin/lib/fence');
const ENV = require('../bin/lib/env');
const S = require('../bin/lib/settings');
const CONFIG = require('../hooks/puritanical-config');

isolateWorkingDirectory();

const runCLI = (args, env) => execCLI(args, { env: { ...process.env, CI: '1', ...env } });

// ── 1. fenced-block removal leaves the rest of the file alone ────────────────

const FAR_GAP = 'top\n\n\n\nbottom (4 newlines above stay)\n';

test('withoutFence changes only the spacing where the block was', () => {
  const txt = `${FAR_GAP}\n${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\n\n\ntail\n`;
  assert.equal(FENCE.withoutFence(txt), `${FAR_GAP}\ntail\n`);
});

test('withoutFence keeps a gap that does not touch the block', () => {
  const txt = `a\n\n\n\nb\n${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\nc\n`;
  assert.equal(FENCE.withoutFence(txt), 'a\n\n\n\nb\nc\n');
});

test('Codex uninstall keeps blank-line runs elsewhere in AGENTS.md', () => {
  const home = path.resolve('home');
  const md = under(home, '.codex', 'AGENTS.md');
  makeDir(path.dirname(md), { recursive: true });
  writeText(md, `${FAR_GAP}\n${FENCE.FENCE_BEGIN}\nrules\n${FENCE.FENCE_END}\nend\n`);
  const r = runCLI(['--uninstall', '--only', 'codex'], { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home });
  assert.equal(r.status, 0, r.out);
  assert.equal(readText(md), `${FAR_GAP}\nend\n`);
});

// ── 2. Gemini extension lists are matched by header ──────────────────────────

test('Gemini list match needs the extension header, not a substring', () => {
  assert.ok(ENV.GEMINI_LISTED.test('\u2713 puritanical (4.0.0)\n Path: /x\n'));
  assert.ok(ENV.GEMINI_LISTED.test('puritanical (4.0.0)'));
  assert.ok(ENV.GEMINI_LISTED.test('puritanical\n'));
  assert.ok(!ENV.GEMINI_LISTED.test('\u2713 puritanical-tools (1.0.0)\n'));
  assert.ok(!ENV.GEMINI_LISTED.test('\u2713 my-puritanical (1.0.0)\n Path: /puritanical\n'));
  assert.ok(ENV.GEMINI_OLD_LISTED.test('\u2713 chisle (3.0.0)\n'));
  assert.ok(!ENV.GEMINI_OLD_LISTED.test('\u2713 chisle-extra (1.0.0)\n'));
});

test('Gemini list match ignores detail lines, and allows colour codes around the mark', () => {
  // Detail lines hold one name a line, indented, under `MCP servers:` and `Excluded tools:`.
  assert.ok(!ENV.GEMINI_LISTED.test('\u2713 puritanical-tools (1.0.0)\n MCP servers:\n  puritanical\n'));
  assert.ok(!ENV.GEMINI_LISTED.test('\u2713 other (1.0.0)\n Excluded tools:\n  puritanical\n'));
  assert.ok(ENV.GEMINI_LISTED.test('\x1b[32m\u2713\x1b[39m puritanical (4.0.0)\n'));
  assert.ok(!ENV.GEMINI_OLD_LISTED.test('\u2713 other (1.0.0)\n MCP servers:\n  chisle\n'));
  assert.ok(ENV.GEMINI_OLD_LISTED.test('\x1b[32m\u2713\x1b[39m chisle (3.0.0)\n'));
});

// ── 3. non-command hooks survive ─────────────────────────────────────────────

test('validateHookFields keeps non-command hooks and drops malformed ones', () => {
  const prompt = { type: 'prompt', prompt: 'check this' };
  const s = { hooks: { Stop: [{ hooks: [prompt, { type: 'command' }, null, { prompt: 'no type' }] }] } };
  S.validateHookFields(s);
  assert.deepEqual(s.hooks.Stop, [{ hooks: [prompt] }]);
});

test('removeHooks removes only our hook objects from a shared entry', () => {
  const mine = { type: 'command', command: 'node /x/puritanical-activate.js' };
  const theirs = { type: 'command', command: 'node /other/keep.js' };
  const prompt = { type: 'prompt', prompt: 'keep me' };
  const s = { hooks: { SessionStart: [{ matcher: 'startup', hooks: [mine, theirs, prompt] }] } };
  assert.equal(S.removeHooks(s, 'puritanical-'), 1);
  assert.deepEqual(s.hooks.SessionStart, [{ matcher: 'startup', hooks: [theirs, prompt] }]);
});

const LOOKALIKES = [
  'node C:/Users/me/puritanical-notes/hook.js',
  'node C:/Users/me/Code/puritanical-tools/hooks/log.js',
  'node C:\\Users\\me\\puritanical-notes\\hook.js',
  'node /home/me/chisle-notes/hook.js',
  'node /home/me/puritanical-hook.txt',
];

test('removeHooks removes a hook that runs one of our hook files, quoted or not', () => {
  const ours = [
    '"C:\\Program Files\\nodejs\\node.exe" "C:\\Users\\me\\.claude\\puritanical-hooks\\puritanical-activate.js"',
    'node /home/me/.claude/puritanical-hooks/puritanical-mode-tracker.js',
    "bash '/home/me/.claude/puritanical-hooks/puritanical-run.js' --x",
    'bash /home/me/.claude/puritanical-hooks/puritanical-statusline.sh',
    'pwsh -File C:\\x\\puritanical-hooks\\puritanical-statusline.ps1',
  ];
  const s = { hooks: { PostToolUse: ours.map(command => ({ hooks: [{ type: 'command', command }] })) } };
  assert.equal(S.removeHooks(s, 'puritanical-'), ours.length);
  assert.equal(s.hooks, undefined);
  const old = { hooks: { Stop: [{ hooks: [{ type: 'command', command: 'node /home/me/chisle-hooks/chisle-activate.js' }] }] } };
  assert.equal(S.removeHooks(old, 'chisle-'), 1);
});

test('removeHooks keeps a hook whose path only holds puritanical- or chisle-', () => {
  const hooks = LOOKALIKES.map(command => ({ type: 'command', command }));
  const s = { hooks: { SessionStart: [{ hooks: [...hooks] }] } };
  assert.equal(S.removeHooks(s, 'puritanical-') + S.removeHooks(s, 'chisle-'), 0);
  assert.deepEqual(s.hooks.SessionStart, [{ hooks }]);
});

test('install then uninstall leaves a user\'s lookalike hooks as they were', () => {
  const cfg = path.resolve('cfg');
  const home = path.resolve('home');
  const empty = path.resolve('empty-bin');
  makeDir(cfg); makeDir(home); makeDir(empty);
  const user = {
    hooks: {
      SessionStart: [{ hooks: [{ type: 'command', command: LOOKALIKES[0] }] }],
      PostToolUse: [{ matcher: 'Bash', hooks: [{ type: 'command', command: LOOKALIKES[1], timeout: 5 }] }],
    },
  };
  writeText(under(cfg, 'settings.json'), JSON.stringify(user, null, 2));
  const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, PATH: empty };
  const on = runCLI(['--only', 'claude', '--config-dir', cfg], env);
  assert.equal(on.status, 0, on.out);
  assert.notDeepEqual(JSON.parse(readText(under(cfg, 'settings.json'))), user);
  const off = runCLI(['--uninstall', '--only', 'claude', '--config-dir', cfg], env);
  assert.equal(off.status, 0, off.out);
  assert.deepEqual(JSON.parse(readText(under(cfg, 'settings.json'))), user);
});

test('removeHooks drops an entry once none of its hooks remain', () => {
  const s = { hooks: { SessionStart: [{ matcher: 'startup', hooks: [{ type: 'command', command: 'node /x/puritanical-a.js' }] }] } };
  assert.equal(S.removeHooks(s, 'puritanical-'), 1);
  assert.equal(s.hooks, undefined);
});

// ── 4. an invalid settings.json stops the install before any file is written ─

test('Claude hook install writes nothing when settings.json is invalid', () => {
  const cfg = path.resolve('cfg');
  const home = path.resolve('home');
  const empty = path.resolve('empty-bin');
  makeDir(cfg); makeDir(home); makeDir(empty);
  writeText(under(cfg, 'settings.json'), '{ not json');
  const r = runCLI(['--only', 'claude', '--config-dir', cfg],
    { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home, PATH: empty });
  assert.match(r.out, /unparseable/);
  assert.equal(exists(under(cfg, 'puritanical-hooks')), false);
  assert.equal(readText(under(cfg, 'settings.json')), '{ not json');
});

// ── 5. MCP server launch: no shell for programs, escaped line for shims ──────

const WIN = { skip: process.platform !== 'win32' };
const NASTY = ['%PATH%', 'a" & calc & "', 'x y', '', '100%', '!x!', 'a^b'];

test('launchPlan spawns a Windows executable directly with literal arguments', () => {
  const find = () => 'C:\\tools\\server.exe';
  assert.deepEqual(CONFIG.launchPlan(['server', ...NASTY], true, find),
    { file: 'C:\\tools\\server.exe', args: NASTY, shell: false });
});

test('launchPlan reports a bare Windows name that is not on PATH as not found', () => {
  assert.deepEqual(CONFIG.launchPlan(['nope', 'a'], true, () => null), { error: 'not found on PATH' });
});

test('launchPlan spawns a missing Windows path as written, for the usual spawn error', () => {
  assert.deepEqual(CONFIG.launchPlan(['C:\\nope\\x', 'a'], true, () => null), { file: 'C:\\nope\\x', args: ['a'], shell: false });
  assert.deepEqual(CONFIG.launchPlan(['.\\x', 'a'], true, () => null), { file: '.\\x', args: ['a'], shell: false });
});

test('launchPlan spawns directly off Windows', () => {
  assert.deepEqual(CONFIG.launchPlan(['npx', ...NASTY], false, () => assert.fail('no lookup')),
    { file: 'npx', args: NASTY, shell: false });
});

test('launchPlan escapes quotes twice and writes % so that cmd cannot start an expansion', () => {
  const plan = CONFIG.launchPlan(['npx', '%PATH%', 'a" & calc & "', 'x y'], true, () => 'C:\\Program Files\\nodejs\\npx.cmd');
  assert.equal(plan.shell, true);
  assert.deepEqual(plan.args, []);
  // Each argument: Windows argv quoting, then every cmd metacharacter except %
  // caret-escaped twice (once for cmd.exe, once for the batch file's %*). Each %
  // is written as %%cd:~,%, which cmd reads as one literal % (the second % opens
  // a zero-length substring of CD): a caret cannot stop %VAR:a=b% expanding.
  assert.equal(plan.file, [
    '"C:\\Program Files\\nodejs\\npx.cmd"',
    '^^^"%%cd:~,%PATH%%cd:~,%^^^"',
    '^^^"a\\^^^" ^^^& calc ^^^& \\^^^"^^^"',
    '^^^"x y^^^"',
  ].join(' '));
});

test('launchPlan writes % in the program path as a literal', () => {
  const plan = CONFIG.launchPlan(['x'], true, () => 'C:\\pct%OS%dir\\srv.cmd');
  assert.equal(plan.file, '"C:\\pct%%cd:~,%OS%%cd:~,%dir\\srv.cmd"');
});

test('findProgram applies PATHEXT and skips the extensionless npm script', () => {
  const have = new Set(['C:\\n\\npx', 'C:\\n\\npx.cmd', 'C:\\b\\tool.exe']);
  const exists1 = f => have.has(f);
  const ext = '.com;.exe;.bat;.cmd';
  assert.equal(CONFIG.findProgram('npx', 'C:\\x;C:\\n', ext, exists1), 'C:\\n\\npx.cmd');
  assert.equal(CONFIG.findProgram('tool', 'C:\\b', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('tool.exe', 'C:\\b', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('C:\\b\\tool', '', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('absent', 'C:\\b', ext, exists1), null);
  // Windows lets a PATH entry be quoted, which is how a folder holding a semicolon is written.
  assert.equal(CONFIG.findProgram('tool', '"C:\\b";C:\\x', ext, exists1), 'C:\\b\\tool.exe');
  assert.equal(CONFIG.findProgram('tool', 'C:\\x;"C:\\b"', ext, exists1), 'C:\\b\\tool.exe');
});

test('findOnPath checks real files with the machine PATHEXT', () => {
  const was = process.env.PATHEXT;
  process.env.PATHEXT = '.js';
  try {
    const self = repoPath('hooks', 'puritanical-config.js');
    assert.equal(CONFIG.findOnPath(self), self);
    assert.equal(CONFIG.findOnPath(self + '.missing'), null);
  } finally {
    if (was === undefined) delete process.env.PATHEXT; else process.env.PATHEXT = was;
  }
});

test('findOnPath counts a Store app alias, which stat refuses with EACCES, as present', (t) => {
  const realStat = fs.statSync;
  t.mock.method(fs, 'statSync', (p, ...rest) => {
    if (/zzalias\.exe$/i.test(String(p))) throw Object.assign(new Error('EACCES: permission denied'), { code: 'EACCES' });
    if (/zzbroken\.exe$/i.test(String(p))) throw Object.assign(new Error('EIO'), { code: 'EIO' });
    return realStat(p, ...rest); // eslint-disable-line security/detect-non-literal-fs-filename -- Passes the stubbed call through to the real stat.
  });
  const was = [process.env.PATH, process.env.PATHEXT];
  process.env.PATH = 'C:\\WindowsApps'; process.env.PATHEXT = '.exe';
  try {
    assert.equal(CONFIG.findOnPath('zzalias'), 'C:\\WindowsApps\\zzalias.exe');
    assert.equal(CONFIG.findOnPath('zzbroken'), null);
  } finally {
    [process.env.PATH, process.env.PATHEXT] = was;
  }
});

// A copy of node.exe in the current directory that leaves ran.txt behind when it
// runs, with NoDefaultCurrentDirectoryInExePath unset whilst `fn` runs: this
// machine may set it, and it hides the current directory from the search.
const WRITES_RAN = ['-e', "require('fs').writeFileSync('ran.txt', 'x')"];
function withLocalExe(name, fn) {
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- Test fixture: copies node.exe into the isolated working directory.
  fs.copyFileSync(process.execPath, under(process.cwd(), name + '.exe')); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
  const was = process.env.NoDefaultCurrentDirectoryInExePath;
  delete process.env.NoDefaultCurrentDirectoryInExePath;
  try { fn(); } finally { if (was !== undefined) process.env.NoDefaultCurrentDirectoryInExePath = was; }
  assert.equal(exists('ran.txt'), false, 'the file in the current directory ran');
}

test('the MCP proxy exits 127 for a bare name that is only in the current directory', WIN, () => {
  withLocalExe('zzsrv-not-on-path', () => {
    const r = spawnSync(process.execPath, [repoPath('hooks', 'puritanical-mcp-proxy.js'), '--', 'zzsrv-not-on-path', ...WRITES_RAN],
      { encoding: 'utf8', input: '', timeout: 15000 });
    assert.equal(r.status, 127);
    assert.match(r.stderr, /cannot start zzsrv-not-on-path: not found on PATH/);
  });
});

test('the MCP proxy, started as on Windows, exits 127 for a bare name that PATH does not hold', () => {
  const proxy = JSON.stringify(repoPath('hooks', 'puritanical-mcp-proxy.js'));
  const boot = `Object.defineProperty(process, 'platform', { value: 'win32' });
    process.argv = [process.execPath, ${proxy}, '--', 'zzsrv-not-on-path', 'a'];
    require('module')._load(${proxy}, null, true);`;
  const r = spawnSync(process.execPath, ['-e', boot], { encoding: 'utf8', input: '', timeout: 15000 });
  assert.equal(r.status, 127);
  assert.match(r.stderr, /cannot start zzsrv-not-on-path: not found on PATH/);
});

test('the installer does not run a bare command that is only in the current directory', WIN, () => {
  withLocalExe('zzcli-not-on-path', () => {
    assert.equal(ENV.hasCmd('zzcli-not-on-path'), false);
    const r = ENV.capture('zzcli-not-on-path', WRITES_RAN);
    assert.equal(r.status, null);
    assert.match(String(r.error && r.error.message), /not found on PATH/);
  });
});

test('hasCmd finds a command on PATH without the current directory', WIN, () => {
  const dir = path.resolve('bin-dir');
  makeDir(dir);
  writeText(under(dir, 'zzhas.exe'), '');
  const was = process.env.PATH;
  process.env.PATH = dir;
  try {
    assert.equal(ENV.hasCmd('zzhas'), true);
    assert.equal(ENV.hasCmd('zzhas-missing'), false);
  } finally {
    process.env.PATH = was;
  }
});

test('quoteWin quotes % and cmd metacharacters', () => {
  assert.equal(CONFIG.quoteWin('%PATH%'), '"%PATH%"');
  assert.equal(CONFIG.quoteWin('plain'), 'plain');
});


// A folder with argv.js (prints its arguments as JSON) and witness.cmd, which
// leaves witness.txt behind if cmd.exe ever runs it.
function shimDir(name) {
  const dir = under(process.cwd(), name);
  makeDir(dir, { recursive: true });
  writeText(under(dir, 'argv.js'), 'process.stdout.write(JSON.stringify(process.argv.slice(2)));');
  writeText(under(dir, 'witness.cmd'), '@echo off\r\necho ran> "%~dp0witness.txt"\r\n');
  return dir;
}
// A shim that forwards its arguments with %*, as npx.cmd and uvx.cmd do.
const plainShim = () => `@echo off\r\n"${process.execPath}" "%~dp0argv.js" %*\r\n`;
// The shape npm's cmd-shim writes for a global package.
const npmShim = () => [
  '@ECHO off', 'GOTO start', ':find_dp0', 'SET dp0=%~dp0', 'EXIT /b', ':start', 'SETLOCAL', 'CALL :find_dp0', '',
  `SET "_prog=${process.execPath}"`,
  'endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%" "%dp0%\\argv.js" %*', '',
].join('\r\n');

// NASTY plus 2 inputs that cmd.exe expanded through carets: %VAR:a=b% and a
// replacement that holds `&<command>`.
const hostile = dir => [...NASTY, '%OS:Windows_NT=x%', `%OS:Windows_NT=&${under(dir, 'witness.cmd')} %`];

function runShim(cmd, find) {
  const plan = CONFIG.launchPlan(cmd, true, find);
  assert.equal(plan.shell, true);
  return spawnSync(plan.file, plan.args, { shell: plan.shell, encoding: 'utf8', windowsHide: true }); // nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true, javascript.lang.security.detect-child-process.detect-child-process
}
function assertLiteral(dir, r, args) {
  assert.equal(exists(under(dir, 'witness.txt')), false, 'cmd.exe ran witness.cmd');
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), args);
}

test('a .cmd shim given by full path receives hostile arguments as literal text', WIN, () => {
  const dir = shimDir('full');
  writeText(under(dir, 'shim.cmd'), plainShim());
  const args = hostile(dir);
  assertLiteral(dir, runShim([under(dir, 'shim.cmd'), ...args], f => f), args);
});

test('a .cmd shim found by PATH and PATHEXT receives hostile arguments as literal text', WIN, () => {
  const dir = shimDir('onpath');
  writeText(under(dir, 'pctshim.cmd'), plainShim());
  const args = hostile(dir);
  const was = [process.env.PATH, process.env.PATHEXT];
  process.env.PATH = `${dir};${was[0]}`; process.env.PATHEXT = '.COM;.EXE;.BAT;.CMD';
  try {
    assertLiteral(dir, runShim(['pctshim', ...args], CONFIG.findOnPath), args);
  } finally {
    [process.env.PATH, process.env.PATHEXT] = was;
  }
});

test('an npm-style .cmd shim receives hostile arguments as literal text', WIN, () => {
  const dir = shimDir('npm');
  writeText(under(dir, 'pkg.cmd'), npmShim());
  const args = hostile(dir);
  assertLiteral(dir, runShim([under(dir, 'pkg.cmd'), ...args], f => f), args);
});

test('a .cmd shim under a folder named with %, & or ^ still runs', WIN, () => {
  for (const name of ['pct%OS%dir', '100%', 'sp ace', 'amp&dir', 'car^et', 'par(en)s']) {
    const dir = shimDir(name);
    writeText(under(dir, 'shim.cmd'), plainShim());
    assertLiteral(dir, runShim([under(dir, 'shim.cmd'), 'a', '%OS%'], f => f), ['a', '%OS%']);
  }
});

test('an .exe server receives hostile arguments as literal text', { skip: process.platform !== 'win32' }, () => {
  const plan = CONFIG.launchPlan([process.execPath, '-e', 'process.stdout.write(JSON.stringify(process.argv.slice(1)))', ...NASTY],
    true, f => f);
  assert.equal(plan.shell, false);
  const r = spawnSync(plan.file, plan.args, { encoding: 'utf8', windowsHide: true });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), NASTY);
});

// cmd.exe cannot carry a CR or LF in a line, so a shim would silently lose the
// rest of its arguments: refuse to start it. An executable is not affected.
const BREAKS = ['a\nb', 'a\r\nb', '\r'];

test('launchPlan refuses a .cmd shim argument that holds a line break', () => {
  for (const bad of BREAKS) {
    const plan = CONFIG.launchPlan(['npx', 'ok', bad, 'last'], true, () => 'C:\\n\\npx.cmd');
    assert.match(plan.error, /line break/);
    assert.equal(plan.file, undefined);
  }
});

test('launchPlan passes a line break to an executable', () => {
  assert.deepEqual(CONFIG.launchPlan(['srv', 'a\nb'], true, () => 'C:\\b\\srv.exe'),
    { file: 'C:\\b\\srv.exe', args: ['a\nb'], shell: false });
});

test('an .exe server receives a line break in an argument', WIN, () => {
  const plan = CONFIG.launchPlan([process.execPath, '-e', 'process.stdout.write(JSON.stringify(process.argv.slice(1)))', ...BREAKS],
    true, f => f);
  const r = spawnSync(plan.file, plan.args, { encoding: 'utf8', windowsHide: true });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), BREAKS);
});

test('the MCP proxy exits 127 and says why when a shim argument holds a line break', WIN, () => {
  const dir = shimDir('brk');
  writeText(under(dir, 'shim.cmd'), plainShim());
  const r = spawnSync(process.execPath, [repoPath('hooks', 'puritanical-mcp-proxy.js'), '--', under(dir, 'shim.cmd'), 'a\nb', 'second'],
    { encoding: 'utf8', input: '', timeout: 15000 });
  assert.equal(r.status, 127);
  assert.match(r.stderr, /cannot start .*shim\.cmd: .*line break/);
  assert.equal(r.stdout, '');
});

test('the installer reports a shim argument with a line break as an error result', WIN, () => {
  const dir = shimDir('brk2');
  writeText(under(dir, 'shim.cmd'), plainShim());
  const r = ENV.capture(under(dir, 'shim.cmd'), ['a\nb', 'second']);
  assert.match(String(r.error && r.error.message), /line break/);
  assert.equal(r.status, null);
  assert.equal(ENV.ranOk(r), false);
});

// ── 6. --update keeps a project rule the user edited ─────────────────────────

const AGENTS = require('../bin/lib/agents');
const SHIPPED = require('../bin/lib/shipped-rules');

function updateRule(rule, label) {
  const lines = [];
  const results = { detected: 0, installed: [], skipped: [], failed: [] };
  const ctx = {
    say: () => {}, warn: () => {}, blankLine: () => {}, note: m => lines.push(m),
    opts: { dryRun: false, force: true, update: true }, results,
  };
  AGENTS.installProjectRule(ctx, { id: 'cursor', label, rule });
  return { lines, results };
}

const RULE = '.cursor/rules/puritanical.mdc';

test('--update keeps an edited project rule and says so', () => {
  makeDir('.cursor/rules', { recursive: true });
  writeText(RULE, 'my own rule\n');
  const { lines, results } = updateRule(RULE, 'Cursor');
  assert.equal(readText(RULE), 'my own rule\n');
  assert.deepEqual(results.skipped, [['cursor', 'edited']]);
  assert.match(lines.join('\n'), /kept .*puritanical\.mdc.*your edits/);
});

test('an explicit --force replaces an edited project rule even with --update, in either order', () => {
  const cline = '.clinerules/puritanical.md';
  const home = path.resolve('home');
  const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home };
  makeDir('.clinerules', { recursive: true });
  for (const [args, replaced] of [[['--update'], false], [['--update', '--force'], true], [['--force', '--update'], true]]) {
    writeText(cline, 'my own rule\n');
    const r = runCLI(['--only', 'cline', ...args], env);
    assert.equal(readText(cline), replaced ? readText(repoPath(cline)) : 'my own rule\n', `${args.join(' ')}: ${r.out}`);
    if (!replaced) assert.match(r.out, /kept .*puritanical\.md.*\(--force replaces it\)/);
  }
});

test('--update --dry-run says it would keep an edited project rule, and --force --dry-run says it would write it', () => {
  const cline = '.clinerules/puritanical.md';
  const home = path.resolve('home');
  const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home };
  makeDir('.clinerules', { recursive: true });
  writeText(cline, 'my own rule\n');
  const keep = runCLI(['--only', 'cline', '--update', '--dry-run'], env);
  assert.match(keep.out, /would keep .*puritanical\.md/);
  assert.doesNotMatch(keep.out, /would write/);
  const write = runCLI(['--only', 'cline', '--update', '--force', '--dry-run'], env);
  assert.match(write.out, /would write/);
  assert.equal(readText(cline), 'my own rule\n');
});

test('--dry-run skips an existing project rule unless --force is given', () => {
  const cline = '.clinerules/puritanical.md';
  const home = path.resolve('home');
  const env = { HOME: home, USERPROFILE: home, PURITANICAL_HOME: home };
  makeDir('.clinerules', { recursive: true });
  writeText(cline, 'my own rule\n');
  const skip = runCLI(['--only', 'cline', '--dry-run'], env);
  assert.match(skip.out, /already in this project \(--force to overwrite\)/);
  assert.doesNotMatch(skip.out, /would write/);
  assert.match(skip.out, /skipped:\s+cline/);
  const overwrite = runCLI(['--only', 'cline', '--force', '--dry-run'], env);
  assert.match(overwrite.out, /would write/);
  assert.equal(readText(cline), 'my own rule\n');
});

test('--update replaces a project rule that matches a released copy', () => {
  const stale = 'a released rule\r\n';
  SHIPPED.add(crypto.createHash('sha256').update(stale.replace(/\r/g, '')).digest('hex'));
  makeDir('.cursor/rules', { recursive: true });
  writeText(RULE, stale);
  const { results } = updateRule(RULE, 'Cursor');
  assert.equal(readText(RULE), readText(repoPath(RULE)));
  assert.deepEqual(results.installed, ['cursor']);
});

test('every project rule the repository ships is in the released list', () => {
  for (const rel of ['.cursor/rules/puritanical.mdc', '.windsurf/rules/puritanical.md', '.clinerules/puritanical.md',
    '.kiro/steering/puritanical.md', '.github/copilot-instructions.md', '.agents/rules/puritanical.md']) {
    const digest = crypto.createHash('sha256').update(readText(repoPath(rel)).replace(/\r/g, '')).digest('hex');
    assert.ok(SHIPPED.has(digest), `${rel} is missing from bin/lib/shipped-rules.js (${digest})`);
  }
});

test('shipped PowerShell scripts stay pure ASCII without requiring a UTF-8 BOM', () => {
  for (const rel of ['install.ps1', 'hooks/puritanical-run.ps1', 'hooks/puritanical-statusline.ps1']) {
    const content = readText(repoPath(rel));
    const bad = Array.from(content).find((ch) => ch.codePointAt(0) > 0x7f);
    assert.equal(bad, undefined, `${rel} contains non-ASCII character ${bad ? `U+${bad.codePointAt(0).toString(16)}` : ''}`);
  }
});
