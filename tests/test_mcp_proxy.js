#!/usr/bin/env node
/* global __dirname, process, require -- Node.js runtime */
// MCP proxy (hooks/puritanical-mcp-proxy.js) end to end against a fake stdio
// server, plus `npx @yungsnat/puritanical@latest mcp wrap|unwrap|status` and Copilot CLI install,
// all inside temp dirs. Run: node --test tests/test_mcp_proxy.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const { spawnSync, execFileSync } = require('child_process');
const isolateWorkingDirectory = require('./fixtures/working-directory');
const { absolutePath, linkStat, makeDir, makeLink, readText, writeText } = require('./helpers/sandbox');

const ROOT = path.join(__dirname, '..');
const PROXY = path.join(ROOT, 'hooks', 'puritanical-mcp-proxy.js');
const SERVER = path.join(__dirname, 'fixtures', 'fake-mcp-server.js');
const CLI = path.join(ROOT, 'bin', 'install.js');
const { quoteWin } = require('../hooks/puritanical-mcp-proxy');

const rpc = (id, method, params) => JSON.stringify({ jsonrpc: '2.0', id, method, params });
isolateWorkingDirectory();

function proxy(lines, env) {
  const r = spawnSync(process.execPath, [PROXY, '--', process.execPath, SERVER], {
    input: lines.join('\n') + '\n', encoding: 'utf8', timeout: 20000,
    env: { ...process.env, PURITANICAL_DEFAULT_MODE: 'on', PURITANICAL_COMPRESS: '', ...env },
  });
  const messages = r.stdout.split('\n').filter(Boolean).map(line => ({ message: JSON.parse(line), line }));
  const byId = Object.fromEntries(messages.map(({ message }) => [message.id, message]));
  const raw = Object.fromEntries(messages.map(({ message, line }) => [message.id, line]));
  return { status: r.status, byId, raw };
}

function direct(lines) {
  const r = spawnSync(process.execPath, [SERVER], { input: lines.join('\n') + '\n', encoding: 'utf8' });
  return Object.fromEntries(r.stdout.split('\n').filter(Boolean).map(line => [JSON.parse(line).id, line]));
}

const LINES = [
  rpc(1, 'initialize', {}),
  rpc(2, 'tools/list'),
  rpc('a', 'tools/call', { name: 'run_logs', arguments: {} }),
  rpc(4, 'tools/call', { name: 'read_file', arguments: {} }),
  rpc(5, 'tools/call', { name: 'run_logs_fail', arguments: {} }),
];

test('proxy compresses tools/call text, salvages the mid-log error, spills the original', () => {
  const state = process.cwd();
  const { status, byId } = proxy(LINES, { PURITANICAL_STATE_DIR: state });
  assert.equal(status, 0);
  const text = byId.a.result.content[0].text;
  assert.ok(text.length < 5000, 'compressed: ' + text.length);
  assert.match(text, /\[puritanical:/);
  assert.match(text, /ERROR: run_logs exploded/);
  assert.equal(byId[5].result.isError, true, 'isError flag kept');
  const stats = JSON.parse(fs.readFileSync('.puritanical-compress-stats.json', 'utf8'));
  assert.equal(stats.events, 2);
  const spilled = fs.readdirSync('puritanical-spill');
  assert.ok(spilled.some(f => f.startsWith('mcp-run_logs-')), spilled.join(','));
});

test('proxy forwards everything that is not an allowed tool result byte-identical', () => {
  const state = process.cwd();
  const { raw } = proxy(LINES, { PURITANICAL_STATE_DIR: state });
  const orig = direct(LINES);
  assert.equal(raw[1], orig[1], 'initialize');
  assert.equal(raw[2], orig[2], 'tools/list is not a tool result');
  assert.equal(raw[4], orig[4], 'read_file feeds edits: never compressed');
});

test('proxy is a pure pass-through when compression is off', () => {
  const state = process.cwd();
  for (const env of [{ PURITANICAL_COMPRESS: '0' }, { PURITANICAL_DEFAULT_MODE: 'off' }]) {
    const { raw } = proxy(LINES, { PURITANICAL_STATE_DIR: state, ...env });
    assert.deepEqual(raw, direct(LINES), JSON.stringify(env));
  }
  assert.ok(!fs.existsSync('.puritanical-compress-stats.json'));
});

test('proxy exits with the server exit code; missing server exits 127', () => {
  const state = process.cwd();
  assert.equal(proxy([rpc(1, 'initialize', {})], { PURITANICAL_STATE_DIR: state, FAKE_MCP_EXIT: '7' }).status, 7);
  const r = spawnSync(process.execPath, [PROXY, '--', 'puritanical-no-such-binary-xyz'], { input: '', encoding: 'utf8' });
  assert.equal(r.status, 127);
  assert.match(r.stderr, /cannot start/);
});

test('unit: responses to unknown ids and cancelled calls stay untouched', () => {
  const { rewriteLine, observeRequest } = require('../hooks/puritanical-mcp-proxy');
  const pending = new Map();
  const big = JSON.stringify({ jsonrpc: '2.0', id: 9, result: { content: [{ type: 'text', text: 'x\n'.repeat(9000) }] } });
  assert.equal(rewriteLine(big, pending), big, 'no pending call');
  observeRequest(rpc(9, 'tools/call', { name: 'logs' }), pending);
  observeRequest(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/cancelled', params: { requestId: 9 } }), pending);
  assert.equal(rewriteLine(big, pending), big, 'cancelled call');
  assert.equal(rewriteLine('not json "result"', pending), 'not json "result"');
});

test('unit: lineSplitter preserves split CRLF, multi-line chunks, rest and size without rescanning', () => {
  const { lineSplitter } = require('../hooks/puritanical-mcp-proxy');
  const seen = [];
  const sp = lineSplitter((line, eol) => seen.push([line, eol]));
  assert.equal(sp.size, 0);
  assert.equal(sp.rest(), '');
  sp.push('ab');
  assert.equal(sp.size, 2);
  sp.push('c\r');
  assert.equal(sp.size, 4);
  sp.push('\ndef\nghi\r\npartial');
  assert.equal(sp.size, 7);
  assert.deepEqual(seen, [['abc', '\r\n'], ['def', '\n'], ['ghi', '\r\n']]);
  assert.equal(sp.rest(), 'partial');
  assert.equal(sp.size, 0);

  const single = [];
  const sp2 = lineSplitter((line, eol) => single.push([line.length, eol]));
  const chunk = 'a'.repeat(4096);
  for (let i = 0; i < 64; i++) sp2.push(chunk);
  sp2.push('\n');
  assert.deepEqual(single, [[4096 * 64, '\n']]);
  assert.equal(sp2.size, 0);
});

// ── npx @yungsnat/puritanical@latest mcp ──────────────────────────────────────────────────────────

function cli(args, env) {
  try {
    return { status: 0, out: execFileSync(process.execPath, [CLI, ...args], { encoding: 'utf8', env: { ...process.env, ...env } }) };
  } catch (e) { return { status: e.status, out: (e.stdout || '') + (e.stderr || '') }; }
}

function isolated() {
  fs.mkdirSync('home');
  fs.mkdirSync('config');
  const home = path.resolve('home');
  const xdg = path.resolve('config');
  return { xdg, env: { PURITANICAL_HOME: home, XDG_CONFIG_HOME: xdg, APPDATA: xdg, COPILOT_HOME: '', CODEX_HOME: '', CLAUDE_CONFIG_DIR: path.join(home, '.claude') } };
}

test('mcp wrap routes stdio servers through the proxy; unwrap restores them exactly', () => {
  const { xdg, env } = isolated();
  const original = {
    mcpServers: {
      gh: { command: 'npx', args: ['-y', '@modelcontextprotocol/server-github'], env: { TOKEN: 'x' } },
      bare: { command: 'my-server' },
      remote: { url: 'https://example.com/mcp' },
    },
    other: true,
  };
  const originalText = JSON.stringify(original, null, 2);
  fs.mkdirSync('home/.cursor', { recursive: true });
  fs.writeFileSync('home/.cursor/mcp.json', originalText);

  const dry = cli(['mcp', 'wrap', '--dry-run'], env);
  assert.match(dry.out, /would wrap gh, bare/);
  assert.deepEqual(JSON.parse(fs.readFileSync('home/.cursor/mcp.json', 'utf8')), original, 'dry run wrote');

  cli(['mcp', 'wrap'], env);
  const wrapped = JSON.parse(fs.readFileSync('home/.cursor/mcp.json', 'utf8')).mcpServers;
  const proxyPath = path.join(xdg, 'puritanical', 'mcp-proxy', 'puritanical-mcp-proxy.js');
  assert.deepEqual(wrapped.gh, { command: process.execPath, args: [proxyPath, '--', 'npx', '-y', '@modelcontextprotocol/server-github'], env: { TOKEN: 'x' } });
  assert.deepEqual(wrapped.bare.args, [proxyPath, '--', 'my-server']);
  assert.deepEqual(wrapped.remote, original.mcpServers.remote, 'url server untouched');
  assert.ok(fs.existsSync('config/puritanical/mcp-proxy/puritanical-mcp-proxy.js'));
  assert.ok(fs.existsSync('config/puritanical/mcp-proxy/puritanical-compress-output.js'));
  // The installed copy must load on its own, without the repository's hooks/.
  const load = spawnSync(process.execPath, ['-e', 'require(process.argv[1])', path.resolve(proxyPath)], { encoding: 'utf8' });
  assert.equal(load.status, 0, load.stderr);
  assert.equal(fs.readFileSync('home/.cursor/mcp.json.puritanical-bak', 'utf8'), originalText);

  assert.match(cli(['mcp', 'wrap'], env).out, /nothing to wrap/, 'idempotent');
  assert.match(cli(['mcp', 'status'], env).out, /Cursor: 2\/2 stdio server\(s\) wrapped/);

  cli(['mcp', 'unwrap'], env);
  assert.deepEqual(JSON.parse(fs.readFileSync('home/.cursor/mcp.json', 'utf8')), original);
  assert.equal(fs.readFileSync('home/.cursor/mcp.json.puritanical-bak', 'utf8'), originalText);
});

test('a desktop host can start the installed MCP proxy without Node on PATH', () => {
  const { xdg, env } = isolated();
  const file = 'home/mcp.json';
  const server = { command: process.execPath, args: [SERVER] };
  fs.writeFileSync(file, JSON.stringify({ mcpServers: { local: server } }));
  assert.equal(cli(['mcp', 'wrap', '--file', file], env).status, 0);
  const { command, args } = JSON.parse(fs.readFileSync(file, 'utf8')).mcpServers.local;
  assert.deepEqual(args, [path.join(xdg, 'puritanical', 'mcp-proxy', 'puritanical-mcp-proxy.js'), '--', process.execPath, SERVER]);
  const result = spawnSync(command, args, {
    env: { ...env, PATH: path.resolve('home') },
    input: rpc(1, 'initialize', {}) + '\n', encoding: 'utf8', timeout: 20000,
  });
  assert.equal(result.status, 0, result.error?.message || result.stderr);
  assert.equal(JSON.parse(result.stdout).result.serverInfo.name, 'fake');
});

test('mcp wrap leaves JSONC files alone and never touches Claude config', () => {
  const { env } = isolated();
  const jsonc = '{\n  // mine\n  "mcpServers": { "a": { "command": "x" } }\n}\n';
  fs.mkdirSync('home/.gemini', { recursive: true });
  fs.writeFileSync('home/.gemini/settings.json', jsonc);
  const claudeTxt = JSON.stringify({ mcpServers: { a: { command: 'x' } } });
  fs.writeFileSync('home/.claude.json', claudeTxt);

  assert.match(cli(['mcp', 'wrap'], env).out, /not strict JSON/);
  assert.equal(fs.readFileSync('home/.gemini/settings.json', 'utf8'), jsonc);
  assert.equal(fs.readFileSync('home/.claude.json', 'utf8'), claudeTxt);
});

test('uninstall dry-run reports restoring wrapped MCP servers', () => {
  const { env } = isolated();
  fs.mkdirSync('home/.kiro/settings', { recursive: true });
  fs.writeFileSync('home/.kiro/settings/mcp.json', JSON.stringify({ mcpServers: { a: { command: 'x' } } }));
  cli(['mcp', 'wrap'], env);
  const before = fs.readFileSync('home/.kiro/settings/mcp.json', 'utf8');
  const r = cli(['--uninstall', '--dry-run', '--no-color'], { ...env, PATH: path.dirname(process.execPath) });
  assert.match(r.out, /restored 1 MCP server command/);
  assert.equal(fs.readFileSync('home/.kiro/settings/mcp.json', 'utf8'), before, 'dry run wrote');
});

// ── Copilot CLI ─────────────────────────────────────────────────────────────

test('copilot-cli install writes ruleset + postToolUse hook; uninstall removes only ours', () => {
  const { env } = isolated();
  const root = path.resolve('home/.copilot');
  fs.mkdirSync('home/.copilot');
  fs.writeFileSync('home/.copilot/copilot-instructions.md', 'my rules\n');

  const r = cli(['--only', 'copilot-cli', '--no-color'], env);
  assert.match(r.out, /Copilot CLI detected/);
  const md = fs.readFileSync('home/.copilot/copilot-instructions.md', 'utf8');
  assert.ok(md.startsWith('my rules\n') && md.includes('<!-- puritanical-begin -->'));
  const hook = JSON.parse(fs.readFileSync('home/.copilot/hooks/puritanical.json', 'utf8'));
  const cmd = hook.hooks.postToolUse[0].bash;
  assert.equal(hook.version, 1);
  assert.match(cmd, /puritanical-hooks[\\/]puritanical-compress-output\.js"$/);

  // The installed hook answers a real Copilot payload with modifiedResult.
  const text = Array.from({ length: 3000 }, (_, i) => 'line ' + i).join('\n') + '\n<shellId: 0 completed with exit code 3>';
  const out = execFileSync(process.execPath, [path.join(root, 'puritanical-hooks', 'puritanical-compress-output.js')], {
    input: JSON.stringify({ sessionId: 's', toolName: 'bash', toolArgs: {}, toolResult: { resultType: 'success', textResultForLlm: text } }),
    encoding: 'utf8', env: { ...process.env, ...env, COPILOT_HOME: root, PURITANICAL_DEFAULT_MODE: '' },
  });
  const res = JSON.parse(out).modifiedResult;
  assert.ok(res.textResultForLlm.length < text.length / 3);
  assert.match(res.textResultForLlm, /exit code 3>$/);

  assert.match(cli(['--only', 'copilot-cli'], env).out, /already/, 'idempotent');

  cli(['--uninstall', '--only', 'copilot-cli'], env);
  assert.equal(fs.readFileSync('home/.copilot/copilot-instructions.md', 'utf8'), 'my rules\n');
  assert.ok(!fs.existsSync('home/.copilot/hooks/puritanical.json'));
  assert.ok(!fs.existsSync('home/.copilot/puritanical-hooks'));
});

test('copilot hook follows PURITANICAL_DEFAULT_MODE=off', () => {
  const text = 'x\n'.repeat(9000);
  const out = execFileSync(process.execPath, [path.join(ROOT, 'hooks', 'puritanical-compress-output.js')], {
    input: JSON.stringify({ sessionId: 's', toolName: 'bash', toolResult: { resultType: 'success', textResultForLlm: text } }),
    encoding: 'utf8', env: { ...process.env, PURITANICAL_DEFAULT_MODE: 'off', COPILOT_HOME: process.cwd() },
  });
  assert.equal(out, '');
});

test('mcp wrap covers Codex TOML: only command/args lines change, unwrap restores the values', () => {
  const { xdg, env } = isolated();
  const original = [
    'model = "gpt-5"  # keep me',
    '',
    '[mcp_servers.context7]',
    'command = "npx"',
    'args = [',
    '  "-y",',
    '  "@upstash/context7-mcp", # pinned',
    ']',
    'env = { KEY = "x" }',
    '',
    '[mcp_servers."my server"]',
    "command = 'my-server'",
    '',
    '[mcp_servers.__proto__]',
    'command = "local-server"',
    '',
    '[mcp_servers.remote]',
    'url = "https://example.com/mcp"',
    '',
    '[profiles.fast]',
    'model = "gpt-5-mini"',
    '',
  ].join('\n');
  fs.mkdirSync('home/.codex');
  fs.writeFileSync('home/.codex/config.toml', original);

  assert.match(cli(['mcp', 'wrap', '--only', 'codex', '--dry-run'], env).out, /would wrap context7, my server, __proto__/);
  assert.equal(fs.readFileSync('home/.codex/config.toml', 'utf8'), original, 'dry run wrote');

  cli(['mcp', 'wrap', '--only', 'codex'], env);
  const proxyPath = path.join(xdg, 'puritanical', 'mcp-proxy', 'puritanical-mcp-proxy.js');
  const wrapped = fs.readFileSync('home/.codex/config.toml', 'utf8');
  assert.ok(wrapped.includes(`command = ${JSON.stringify(process.execPath)}\nargs = [${JSON.stringify(proxyPath)}, "--", "npx", "-y", "@upstash/context7-mcp"]\nenv = { KEY = "x" }`));
  assert.ok(wrapped.includes(`args = [${JSON.stringify(proxyPath)}, "--", "my-server"]`));
  assert.ok(wrapped.includes('url = "https://example.com/mcp"') && wrapped.includes('model = "gpt-5"  # keep me') && wrapped.includes('[profiles.fast]'));
  assert.match(cli(['mcp', 'status', '--only', 'codex'], env).out, /Codex: 3\/3 stdio server\(s\) wrapped/);

  cli(['mcp', 'unwrap', '--only', 'codex'], env);
  const restored = fs.readFileSync('home/.codex/config.toml', 'utf8');
  assert.ok(restored.includes('[mcp_servers.context7]\ncommand = "npx"\nargs = ["-y", "@upstash/context7-mcp"]\nenv = { KEY = "x" }'));
  assert.ok(restored.includes('[mcp_servers."my server"]\ncommand = "my-server"'));
  assert.ok(restored.includes('[mcp_servers.__proto__]\ncommand = "local-server"\n\n[mcp_servers.remote]'));
});

test('mcp wrap covers Antigravity mcp_config.json and VS Code Copilot mcp.json ("servers")', () => {
  const { xdg, env } = isolated();
  const agOrig = { mcpServers: { fs: { command: 'npx', args: ['-y', 'server-fs'] } } };
  const vsOrig = { servers: { mem: { type: 'stdio', command: 'npx', args: ['-y', 'server-memory'] }, web: { type: 'http', url: 'https://x/mcp' } }, inputs: [] };
  const vsDir = process.platform === 'darwin' ? 'home/Library/Application Support/Code/User' : 'config/Code/User';
  const vsFile = path.join(vsDir, 'mcp.json');
  makeDir('home/.gemini/config', { recursive: true });
  makeDir(vsDir, { recursive: true });
  writeText('home/.gemini/config/mcp_config.json', JSON.stringify(agOrig, null, 2));
  writeText(vsFile, JSON.stringify(vsOrig, null, 2));

  const out = cli(['mcp', 'wrap'], env).out;
  assert.match(out, /Antigravity: wrapped fs/);
  assert.match(out, /GitHub Copilot: wrapped mem/);
  const proxyPath = path.join(xdg, 'puritanical', 'mcp-proxy', 'puritanical-mcp-proxy.js');
  const wrapped = JSON.parse(readText(vsFile));
  assert.deepEqual(wrapped.servers.mem.args, [proxyPath, '--', 'npx', '-y', 'server-memory']);
  assert.deepEqual(wrapped.servers.web, vsOrig.servers.web, 'http server untouched');

  cli(['mcp', 'unwrap'], env);
  assert.deepEqual(JSON.parse(readText('home/.gemini/config/mcp_config.json')), agOrig);
  assert.deepEqual(JSON.parse(readText(vsFile)), vsOrig);
});

test('mcp wrap replaces a planted proxy-file link without writing through it', () => {
  const { env } = isolated();
  const proxyDir = path.join('config', 'puritanical', 'mcp-proxy');
  makeDir(proxyDir, { recursive: true });
  writeText('sentinel.txt', 'do not touch\n');
  makeLink(absolutePath('sentinel.txt'), path.join(proxyDir, 'puritanical-mcp-proxy.js'));
  makeLink(absolutePath('sentinel.txt'), path.join(proxyDir, 'package.json'));

  assert.equal(cli(['mcp', 'wrap'], env).status, 0);
  assert.equal(readText('sentinel.txt'), 'do not touch\n');
  for (const [file, content] of [
    ['puritanical-mcp-proxy.js', readText(PROXY)],
    ['package.json', '{ "type": "commonjs" }\n'],
  ]) {
    const st = linkStat(path.join(proxyDir, file));
    assert.ok(st.isFile() && !st.isSymbolicLink(), file);
    assert.equal(readText(path.join(proxyDir, file)), content, file);
  }
});

// Windows argv rules (the C runtime's parser): 2n backslashes before a quote
// give n and a delimiter, 2n+1 give n and a literal quote, others are literal.
function parseWinArgs(line) {
  const args = [];
  let cur = null;
  let quoted = false;
  for (let i = 0; i < line.length; i++) {
    let n = 0;
    while (line.charAt(i) === '\\') { n++; i++; }
    if (line.charAt(i) === '"') {
      cur = (cur || '') + '\\'.repeat(n >> 1);
      if (n % 2) cur += '"';
      else quoted = !quoted;
    } else {
      if (n) cur = (cur || '') + '\\'.repeat(n);
      if (i >= line.length) break;
      if (!quoted && /\s/.test(line.charAt(i))) {
        if (cur !== null) args.push(cur);
        cur = null;
      } else cur = (cur || '') + line.charAt(i);
    }
  }
  if (cur !== null) args.push(cur);
  return args;
}

const TRICKY_ARGS = ['', 'plain', 'two words', 'C:\\Program Files\\', 'end\\\\', 'a\\"b', 'a\\\\"b c', 'say "hi"',
  '"', '\\', 'x \\\\\\', 'mid\\dle path', '\\\\server\\share x', 'tab\there'];

test('quoteWin round-trips tricky arguments through the Windows argv rules', () => {
  assert.equal(quoteWin('a b\\'), '"a b\\\\"');
  assert.equal(quoteWin('a\\"b'), '"a\\\\\\"b"');
  assert.deepEqual(parseWinArgs(TRICKY_ARGS.map(a => quoteWin(a)).join(' ')), TRICKY_ARGS);
  // Even and odd backslash runs before a quote, mid-argument and at the end.
  const runs = [];
  for (let n = 0; n <= 5; n++) {
    const bs = '\\'.repeat(n);
    runs.push(`a ${bs}"b`, `a ${bs}`, `${bs}"`, `x${bs}y z`);
  }
  assert.deepEqual(parseWinArgs(runs.map(a => quoteWin(a)).join(' ')), runs);
});

test('quoteWin arguments reach a real Windows process intact', { skip: process.platform !== 'win32' }, () => {
  const cmd = [process.execPath, '-e', 'process.stdout.write(JSON.stringify(process.argv.slice(1)))', ...TRICKY_ARGS];
  const r = spawnSync(cmd.map(a => quoteWin(a)).join(' '), [], { shell: true, encoding: 'utf8', windowsHide: true }); // nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), TRICKY_ARGS);
});
