#!/usr/bin/env node
/* global require -- Node.js runtime */
// Every trim counted in the savings ledger (`--stats`) must happen before the
// text is first sent to the model. A provider caches a prompt prefix only
// while it stays byte-identical, so a trim of text already sent would force
// the rest of the conversation to be written to the cache again. A trim made
// on the way in cannot. This pins each ledger writer to the hook or stream
// that hands a tool result over for the first time; a new writer fails here
// until it is classified.
// Run: node --test tests/test_cache_prefix.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { linkStat, listDir, readJson, readText, repoPath } = require('./helpers/sandbox');

// file → the function or handler that records savings, and the text it then
// hands over in place of the tool's own result.
const WRITERS = [
  ['hooks/puritanical-compress-output.js', 'main', 'updatedToolOutput'],
  ['hooks/puritanical-compress-output.js', 'main', 'modifiedResult'],
  ['tools/src/hooks/compress/mod.rs', 'finish_claude_output', '"updatedToolOutput"'],
  ['tools/src/hooks/compress/mod.rs', 'finish_copilot_output', '"modifiedResult"'],
  ['hooks/puritanical-run.js', 'run', 'process.stdout.write(res[0])'],
  ['tools/src/hooks/run/exec.rs', 'emit_filtered', 'stdout.write_all(&out_bytes)'],
  ['hooks/puritanical-mcp-proxy.js', 'rewriteLine', 'return JSON.stringify(msg)'],
  ['.opencode/plugins/puritanical.mjs', 'tool.execute.after', 'output.output = updated'],
  ['.opencode/plugins-v2/puritanical/setup.cjs', 'execute.after', 'return updated'],
];
const ROOTS = ['bin', 'hooks', 'pi-extension', '.opencode', 'tools/src'];
const CALL = /(?<!function |fn )\b(?:recordSavings|record_savings)\(/g;
const UNIT = /(?:^|\n)\s*(?:async\s+)?(?:pub\s+)?(?:function|fn)\s+(\w+)|'((?:tool\.)?execute\.after|experimental\.chat\.messages\.transform)'/g;

function sources(rel) {
  const abs = repoPath(...rel.split('/'));
  if (linkStat(abs).isDirectory()) return listDir(abs).flatMap(name => sources(`${rel}/${name}`));
  return /\.(?:c?js|mjs|rs)$/.test(rel) ? [rel] : [];
}

// The function or handler around each ledger call, with its text.
function writers(rel) {
  const src = readText(repoPath(...rel.split('/')));
  const units = [...src.matchAll(UNIT)].map(m => ({ at: m.index, name: m[1] || m[2] }));
  return [...src.matchAll(CALL)].map(call => {
    const i = units.findLastIndex(u => u.at < call.index);
    const end = i + 1 < units.length ? units[i + 1].at : src.length;
    return { rel, name: units[i].name, body: src.slice(units[i].at, end) };
  });
}

test('every savings-ledger writer replaces a tool result before it is first sent', () => {
  const found = ROOTS.flatMap(sources).flatMap(writers);
  assert.deepEqual(found.map(w => `${w.rel} ${w.name}`).sort(), WRITERS.map(([rel, name]) => `${rel} ${name}`).sort());
  for (const [rel, name, sends] of WRITERS) {
    const w = found.find(f => f.rel === rel && f.name === name);
    assert.ok(w.body.includes(sends), `${rel} ${name} must hand over ${sends}`);
  }
});

test('the compressor and the command wrapper run before the model sees the result', () => {
  const hooks = readJson(repoPath('.claude-plugin', 'plugin.json')).hooks;
  const events = script => Object.keys(hooks).filter(e => JSON.stringify(hooks[e]).includes(script));
  assert.deepEqual(events('puritanical-compress-output'), ['PostToolUse']);
  assert.deepEqual(events('puritanical-run'), ['PreToolUse']);
  const claude = readText(repoPath('bin', 'lib', 'claude.js'));
  assert.match(claude, /addCommandHook\(settings, 'PostToolUse',\s*\{ \.\.\.spec\('compress-output'\)/);
  assert.match(claude, /addCommandHook\(settings, 'PreToolUse',\s*\{ \.\.\.spec\('run'\)/);
  assert.match(readText(repoPath('bin', 'lib', 'agents.js')), /hooks: \{\s*postToolUse: \[/);
  // The MCP proxy rewrites the server's reply on its way to the agent.
  assert.match(readText(repoPath('hooks', 'puritanical-mcp-proxy.js')), /out = rewriteLine\(line, pending\)/);
});
