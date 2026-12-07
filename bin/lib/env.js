/* global module, process, require, __dirname -- Node.js runtime */
// puritanical installer: platform, process and directory helpers shared by the
// install, uninstall and update paths.

'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const cp = require('child_process');
const { getOpencodeDir, getOpencodeStateDir, launchPlan, findOnPath } = require('../../hooks/puritanical-config');

// This fork. The Claude marketplace, Gemini extension and pi package all come
// from it, not from the upstream Chisle repository or npm package.
const REPO = 'yungSNAT/Puritanical';
const IS_WIN = process.platform === 'win32';
// Repo root = parent of bin/. Installed package or local clone both work.
const REPO_ROOT = path.resolve(__dirname, '..', '..');
const COMPRESSOR = ['puritanical-compress-output.js', 'puritanical-command-filters.js', 'puritanical-config.js',
  'puritanical-core-wasm.cjs', 'puritanical-core.wasm'];
const COMMONJS_PACKAGE = '{ "type": "commonjs" }\n';

function die(msg) { process.stderr.write(msg + '\n'); process.exit(2); }

function expandHome(p) { return p.replace(/^~/, os.homedir()).replace(/^\$HOME/, os.homedir()); }

// POSIX `command -v` without a shell: an executable regular file in a PATH
// directory. Empty PATH entries (the current directory) are not searched.
function onPath(cmd) {
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    if (!dir) continue;
    const file = path.join(dir, cmd); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    try {
      fs.accessSync(file, fs.constants.X_OK);
      if (isFile(file)) return true;
    } catch {}
  }
  return false;
}

function hasCmd(cmd) {
  try {
    // where.exe would also search the current directory; findOnPath reads PATH alone.
    return IS_WIN ? findOnPath(cmd) !== null : onPath(cmd);
  } catch { return false; }
}

function statOf(p) {
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- Detection probes fixed agent directories under the home directory or PATH.
  try { return fs.statSync(p); } catch { return null; } // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
}
function isDir(p) { const st = statOf(p); return !!st && st.isDirectory(); }
function isFile(p) { const st = statOf(p); return !!st && st.isFile(); }

function spawnX(cmd, args, o) {
  // .cmd shims (npm-installed agent CLIs) need cmd.exe on Windows; launchPlan
  // escapes their arguments and runs anything else without a shell.
  const plan = launchPlan([cmd, ...args], IS_WIN, findOnPath);
  if (plan.error) return { status: null, error: new Error(plan.error) };
  return cp.spawnSync(plan.file, plan.args, Object.assign({ shell: plan.shell }, o || {})); // nosemgrep: javascript_exec_rule-child-process, javascript.lang.security.detect-child-process.detect-child-process
}
function run(cmd, args, dry) {
  if (dry) { process.stdout.write(`  would run: ${cmd} ${args.join(' ')}\n`); return { status: 0 }; }
  process.stdout.write(`  $ ${cmd} ${args.join(' ')}\n`);
  return spawnX(cmd, args, { stdio: 'inherit' });
}

// spawnSync reports a missing binary as { status: null, error: ENOENT } and a
// signal death as { status: null, signal }. `(r.status || 0) === 0` reads both
// as success, so a machine without the CLI was told the install succeeded.
// Only an explicit exit code of 0 counts.
function ranOk(r) {
  return !!r && !r.error && r.status === 0;
}
const CAPTURE_TIMEOUT_MS = 15000;
function capture(cmd, args, timeout = CAPTURE_TIMEOUT_MS) {
  let r;
  try { r = spawnX(cmd, args, { encoding: 'utf8', timeout, killSignal: 'SIGKILL' }); } catch { return { status: 1, stdout: '', stderr: '' }; }
  // Callers read a timed-out child as "nothing listed", so say why.
  if (r && r.error && r.error.code === 'ETIMEDOUT') {
    process.stderr.write(`  warning: \`${cmd} ${args.join(' ')}\` gave no answer within ${Math.ceil(timeout / 1000)} s; its result was skipped\n`);
  }
  return r;
}
// True when `<cmd> <args>` exits 0 and its output matches pattern, by default
// "puritanical" (plugin/extension lists).
function listsPuritanical(cmd, args, pattern = /puritanical/i) {
  const r = capture(cmd, args);
  return r.status === 0 && pattern.test(r.stdout || '');
}

// The Claude plugin and Gemini extension as installs before 4.0.0 named them.
const OLD_PLUGIN = 'chisle@chisle'; // formerly Chisle
const OLD_LISTED = /\bchisle\b/i; // formerly Chisle
// `gemini extensions list` opens each extension with a header line, a status
// mark (possibly inside colour codes) then the name (`✓ puritanical (4.0.0)`).
// A longer name, a path, or a name on an indented detail line (`MCP servers:`,
// `Excluded tools:`) is not ours.
const GEMINI_LISTED = /^(?:puritanical|\S+ puritanical)(?= \(|$)/im;
const GEMINI_OLD_LISTED = /^(?:chisle|\S+ chisle)(?= \(|$)/im; // formerly Chisle

function claudeDir(opts) {
  if (opts.configDir) return opts.configDir;
  if (process.env.CLAUDE_CONFIG_DIR) return process.env.CLAUDE_CONFIG_DIR;
  return path.join(os.homedir(), '.claude');
}

// Home dir for Puritanical-managed global targets. PURITANICAL_HOME overrides it
// (tests, containers); mirrors the CLAUDE_CONFIG_DIR precedent for Claude.
function homeDir() { return process.env.PURITANICAL_HOME || os.homedir(); }

function opencodeDir() { return getOpencodeDir({ home: homeDir() }); }
// Copilot CLI reads hooks, instructions and MCP config under COPILOT_HOME.
function copilotDir() { return process.env.COPILOT_HOME || path.join(homeDir(), '.copilot'); }
function opencodeStateDir() { return getOpencodeStateDir({ home: homeDir() }); }
// Antigravity's user-level folder: its global hooks.json, our runner copy and its state.
function antigravityDir() { return path.join(homeDir(), '.gemini', 'config'); }
function opencodeMajor() {
  let r = capture('opencode', ['--version']);
  if (!ranOk(r)) r = capture('opencode2', ['--version']);
  const match = ranOk(r) && String(r.stdout || '').match(/(\d+)\./);
  return match ? Number(match[1]) : 1;
}

module.exports = {
  REPO, IS_WIN, REPO_ROOT, COMPRESSOR, COMMONJS_PACKAGE, OLD_PLUGIN, OLD_LISTED, GEMINI_LISTED, GEMINI_OLD_LISTED, CAPTURE_TIMEOUT_MS, die, expandHome, hasCmd, isDir, isFile,
  run, ranOk, capture, listsPuritanical, claudeDir, homeDir, opencodeDir, copilotDir,
  opencodeStateDir, opencodeMajor, antigravityDir,
};
