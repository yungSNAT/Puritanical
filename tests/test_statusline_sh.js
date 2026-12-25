#!/usr/bin/env node
/* global Buffer, process, require -- Node.js runtime */
// Tests for hooks/puritanical-statusline.sh (pure-Bash builtins, caps, symlinks and edge cases).
// Run: node --test tests/test_statusline_sh.js

'use strict';

const { spawnSync } = require('node:child_process');
const { test } = require('node:test');
const assert = require('node:assert/strict');
const {
  exists, makeDir, makeLink, readText, repoPath, tempRoot, under, writeText,
} = require('./helpers/sandbox');

const SCRIPT = repoPath('hooks', 'puritanical-statusline.sh');

function findBash() {
  if (process.platform !== 'win32') {
    const which = spawnSync('sh', ['-c', 'command -v bash'], { encoding: 'utf8' });
    const resolved = which.status === 0 ? (which.stdout || '').trim() : '';
    const candidates = [resolved, '/bin/bash', '/usr/bin/bash'].filter(exe => exe.startsWith('/'));
    for (const exe of candidates) {
      if (!exists(exe)) continue;
      const check = spawnSync(exe, ['--version'], { encoding: 'utf8' });
      if (check.status === 0) return exe;
    }
    return null;
  }
  const candidates = [
    'C:\\Program Files\\Git\\bin\\bash.exe',
    'C:\\Program Files (x86)\\Git\\bin\\bash.exe',
  ];
  for (const exe of candidates) {
    if (!exists(exe)) continue;
    const check = spawnSync(exe, ['--version'], { encoding: 'utf8' });
    if (check.status === 0) return exe;
  }
  return null;
}

const BASH = findBash();
const HAS_STRFTIME = BASH
  ? spawnSync(BASH, [
      '-c',
      '[ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 2 ]; }',
    ]).status === 0
  : false;

function toPosix(p) {
  if (process.platform !== 'win32') return p;
  return p.replace(/\\/g, '/').replace(/^([A-Za-z]):/, (_, d) => '/' + d.toLowerCase());
}

function runStatusline(cfgDir, opts = {}) {
  const {
    flag, flagDir, flagSymlink, stats, statsDir, statsSymlink,
    stdin = '', home, lcAll, pathOverride, timeout = 15000,
  } = opts;
  const noColor = Object.prototype.hasOwnProperty.call(opts, 'noColor') ? opts.noColor : '1';
  makeDir(cfgDir, { recursive: true });
  const flagPath = under(cfgDir, '.puritanical-active');
  const statsPath = under(cfgDir, '.puritanical-compress-stats.json');

  if (flagDir) {
    makeDir(flagPath);
  } else if (flagSymlink) {
    makeLink(flagSymlink, flagPath);
  } else if (flag !== undefined && flag !== null) {
    writeText(flagPath, flag);
  }

  if (statsDir) {
    makeDir(statsPath);
  } else if (statsSymlink) {
    makeLink(statsSymlink, statsPath);
  } else if (stats !== undefined && stats !== null) {
    writeText(statsPath, stats);
  }

  const env = { ...process.env };
  if (home !== undefined) {
    delete env.CLAUDE_CONFIG_DIR;
    env.HOME = toPosix(home);
  } else {
    env.CLAUDE_CONFIG_DIR = toPosix(cfgDir);
  }
  if (noColor === undefined) delete env.NO_COLOR;
  else env.NO_COLOR = noColor;
  if (lcAll === undefined) delete env.LC_ALL;
  else env.LC_ALL = lcAll;
  if (pathOverride !== undefined) env.PATH = pathOverride;

  const res = spawnSync(BASH, [toPosix(SCRIPT)], {
    input: stdin,
    env,
    maxBuffer: 4 * 1024 * 1024,
    timeout,
  });
  return {
    status: res.status,
    stdout: (res.stdout || Buffer.alloc(0)).toString('utf8'),
    stderr: (res.stderr || Buffer.alloc(0)).toString('utf8'),
    error: res.error,
  };
}

function canSymlink(root) {
  const target = under(root, 'sym-target');
  const link = under(root, 'sym-link');
  writeText(target, 'on');
  try {
    makeLink(target, link);
    return true;
  } catch {
    return false;
  }
}

test('statusline.sh handles active, inactive, case, whitelist and NO_COLOR modes', (t) => {
  if (!BASH) { t.skip('bash unavailable'); return; }
  const root = tempRoot(t, 'puritanical-sl-modes-');
  const ansi = '\x1b[38;2;229;228;226;48;2;102;2;60m[PURITANICAL]\x1b[0m';

  const cases = [
    ['on', 'on', '1', '[PURITANICAL]'],
    ['off', 'off', '1', '[PURITANICAL]'],
    ['ON-crlf', 'ON\r\n', '1', '[PURITANICAL]'],
    ['Off-spaces', '  Off  \n', '1', '[PURITANICAL]'],
    ['punct-strip', '!!o\tn!!', '1', '[PURITANICAL]'],
    ['nul-in-on', Buffer.from('o\0n'), '1', '[PURITANICAL]'],
    ['nul-in-off-extra', Buffer.from('off\0x'), '1', ''],
    ['active-rejected', 'active', '1', ''],
    ['inactive-rejected', 'inactive', '1', ''],
    ['strict-rejected', 'strict', '1', ''],
    ['minimal-rejected', 'minimal', '1', ''],
    ['ansi-escape-rejected', '\x1b[31mon', '1', ''],
    ['empty', '', '1', ''],
    ['missing', null, '1', ''],
    ['no-color-unset', 'on', undefined, ansi],
    ['no-color-empty', 'on', '', ansi],
    ['no-color-0', 'on', '0', '[PURITANICAL]'],
  ];

  for (const [name, flag, noColor, expected] of cases) {
    const res = runStatusline(under(root, name), { flag, noColor });
    assert.equal(res.status, 0, name);
    assert.equal(res.stdout, expected, name);
  }
});

test('statusline.sh renders rate limits, reset times, cost fallback and stats', (t) => {
  if (!BASH) { t.skip('bash unavailable'); return; }
  const root = tempRoot(t, 'puritanical-sl-data-');
  const now = Math.floor(Date.now() / 1000);
  const minBase = now - (now % 60) + 30;

  // Full five_hour + seven_day + stats with empty PATH proves zero external spawns on Bash >= 4.2.
  const fullJson = JSON.stringify({
    rate_limits: {
      five_hour: { used_percentage: 42.7, resets_at: minBase + 8040 },
      seven_day: { used_percentage: 19.2, resets_at: minBase + 273600 },
    },
  });
  const full = runStatusline(under(root, 'full'), {
    flag: 'on',
    stdin: fullJson,
    stats: '{"savedChars":48000}',
    pathOverride: HAS_STRFTIME ? '' : undefined,
  });
  assert.equal(full.status, 0);
  assert.match(full.stdout, /^\[PURITANICAL\] Session: ████░░░░░░ 42% ⟳2h1[34]m \| Weekly: █░░░░░░░░░ 19% ⟳3d[34]h ⇣12k tok$/);

  const zeroPct = runStatusline(under(root, 'zero-pct-5m'), {
    flag: 'on',
    stdin: JSON.stringify({ rate_limits: { five_hour: { used_percentage: 0, resets_at: now + 300 } } }),
  });
  assert.equal(zeroPct.status, 0);
  assert.match(zeroPct.stdout, /^\[PURITANICAL\] Session: ░░░░░░░░░░ 0% ⟳[45]m$/);

  const partials = [
    ['over-100', JSON.stringify({ rate_limits: { five_hour: { used_percentage: 150 } } }), '[PURITANICAL] Session: ██████████ 150%'],
    ['neg-pct-ignored', JSON.stringify({ rate_limits: { five_hour: { used_percentage: -5 } } }), '[PURITANICAL]'],
    ['dot-pct-ignored', '{"five_hour":{"used_percentage":.5}}', '[PURITANICAL]'],
    ['dots-pct-ignored', '{"five_hour":{"used_percentage":..}}', '[PURITANICAL]'],
    ['triple-dot-pct-ignored', '{"five_hour":{"used_percentage":1.2.3}}', '[PURITANICAL]'],
    ['octal-08-pct', '{"five_hour":{"used_percentage":08}}', '[PURITANICAL] Session: ░░░░░░░░░░ 8%'],
    ['octal-09-pct', '{"five_hour":{"used_percentage":09}}', '[PURITANICAL] Session: ░░░░░░░░░░ 9%'],
    ['octal-020-pct', '{"five_hour":{"used_percentage":020}}', '[PURITANICAL] Session: ██░░░░░░░░ 20%'],
    ['malformed-ts-dots', '{"five_hour":{"used_percentage":10,"resets_at":..}}', '[PURITANICAL] Session: █░░░░░░░░░ 10%'],
    ['malformed-ts-123', '{"five_hour":{"used_percentage":10,"resets_at":1.2.3}}', '[PURITANICAL] Session: █░░░░░░░░░ 10%'],
    ['past-ts-omitted', JSON.stringify({ rate_limits: { five_hour: { used_percentage: 50, resets_at: now - 100 } } }), '[PURITANICAL] Session: █████░░░░░ 50%'],
    ['zero-ts-omitted', JSON.stringify({ rate_limits: { five_hour: { used_percentage: 50, resets_at: 0 } } }), '[PURITANICAL] Session: █████░░░░░ 50%'],
    ['seven-only', JSON.stringify({ rate_limits: { seven_day: { used_percentage: 73 } } }), '[PURITANICAL] Weekly: ███████░░░ 73%'],
    ['second-obj', '{"five_hour":{"foo":1},"five_hour":{"used_percentage":25}}', '[PURITANICAL] Session: ██░░░░░░░░ 25%'],
    ['nested-same-line', '{"five_hour":{"a":1,"five_hour":{"used_percentage":20}}}', '[PURITANICAL] Session: ██░░░░░░░░ 20%'],
    ['multiline-ignored', '{\n  "five_hour": {\n    "used_percentage": 50\n  }\n}', '[PURITANICAL]'],
    ['unclosed-then-line2', '"five_hour":{"a":1\n"five_hour":{"used_percentage":50}\n', '[PURITANICAL] Session: █████░░░░░ 50%'],
    ['two-same-field', '{"five_hour":{"used_percentage":10,"used_percentage":20}}', '[PURITANICAL] Session: █░░░░░░░░░ 10%'],
    ['bad-then-good-field', '{"five_hour":{"used_percentage":"bad","used_percentage":42}}', '[PURITANICAL] Session: ████░░░░░░ 42%'],
    ['dots-then-good-field', '{"five_hour":{"used_percentage":1.2.3,"used_percentage":42}}', '[PURITANICAL] Session: ████░░░░░░ 42%'],
    ['space-after-colon', '{"five_hour":{"used_percentage": 50}}', '[PURITANICAL]'],
    ['cost-fallback', '{"cost":{"total_cost_usd":1.236}}', '[PURITANICAL] Session: $1.24'],
    ['cost-zero', '{"cost":{"total_cost_usd":0}}', '[PURITANICAL] Session: $0.00'],
    ['cost-octal-08', '{"cost":{"total_cost_usd":08}}', '[PURITANICAL] Session: $8.00'],
    ['cost-octal-09', '{"cost":{"total_cost_usd":09}}', '[PURITANICAL] Session: $9.00'],
    ['cost-octal-020', '{"cost":{"total_cost_usd":020}}', '[PURITANICAL] Session: $20.00'],
    ['cost-dots-ignored', '{"cost":{"total_cost_usd":..}}', '[PURITANICAL]'],
    ['cost-123-ignored', '{"cost":{"total_cost_usd":1.2.3}}', '[PURITANICAL]'],
    ['cost-ignored', '{"five_hour":{"used_percentage":10},"cost":{"total_cost_usd":9.99}}', '[PURITANICAL] Session: █░░░░░░░░░ 10%'],
    ['corrupt-json', '{broken', '[PURITANICAL]'],
    ['empty-stdin', '', '[PURITANICAL]'],
  ];
  for (const [name, stdin, expected] of partials) {
    const res = runStatusline(under(root, name), { flag: 'on', stdin });
    assert.equal(res.status, 0, name);
    assert.equal(res.stdout, expected, name);
  }

  const statsCases = [
    ['zero', '{"savedChars":0}', '[PURITANICAL]'],
    ['three', '{"savedChars":3}', '[PURITANICAL]'],
    ['four', '{"savedChars":4}', '[PURITANICAL] ⇣1 tok'],
    ['kilo', '{"savedChars":4000}', '[PURITANICAL] ⇣1k tok'],
    ['octal-04000', '{"savedChars":04000}', '[PURITANICAL] ⇣1k tok'],
    ['octal-08000', '{"savedChars":08000}', '[PURITANICAL] ⇣2k tok'],
    ['octal-08', '{"savedChars":08}', '[PURITANICAL] ⇣2 tok'],
    ['octal-09', '{"savedChars":09}', '[PURITANICAL] ⇣2 tok'],
    ['octal-020', '{"savedChars":020}', '[PURITANICAL] ⇣5 tok'],
    ['dots-ignored', '{"savedChars":..}', '[PURITANICAL]'],
    ['triple-dot-ignored', '{"savedChars":4000.1.2}', '[PURITANICAL]'],
    ['mega', '{"savedChars":4000000}', '[PURITANICAL] ⇣1M tok'],
    ['corrupt', '{nope', '[PURITANICAL]'],
    ['space-colon', '{"savedChars": 4000}', '[PURITANICAL]'],
    ['nul-before', Buffer.from('\0{"savedChars":4000}'), '[PURITANICAL]'],
    ['nul-after', Buffer.from('{"savedChars":4000}\0'), '[PURITANICAL]'],
    ['beyond-256', ' '.repeat(256) + '{"savedChars":4000}', '[PURITANICAL]'],
    ['utf8-byte-cap', Buffer.concat([Buffer.from('😀'.repeat(64)), Buffer.from('{"savedChars":4000}')]), '[PURITANICAL]'],
  ];
  for (const [name, stats, expected] of statsCases) {
    const res = runStatusline(under(root, 'stats-' + name), { flag: 'on', stats, lcAll: 'en_US.UTF-8' });
    assert.equal(res.status, 0, name);
    assert.equal(res.stdout, expected, name);
  }

  const largeTs = runStatusline(under(root, 'large-ts'), {
    flag: 'on',
    stdin: '{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":9999999999}}}',
  });
  assert.equal(largeTs.status, 0);
  assert.match(largeTs.stdout, /^\[PURITANICAL\] Session: █░░░░░░░░░ 10% ⟳\d+d\d+h$/);

  // Leading-zero timestamps parse as base 10 (not octal or arithmetic syntax errors).
  const unquotedOctalTs = runStatusline(under(root, 'unquoted-octal-ts'), {
    flag: 'on',
    stdin: '{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":09999999999}}}',
  });
  assert.equal(unquotedOctalTs.status, 0);
  assert.match(unquotedOctalTs.stdout, /^\[PURITANICAL\] Session: █░░░░░░░░░ 10% ⟳\d+d\d+h$/);

  const unquoted08Ts = runStatusline(under(root, 'unquoted-08-ts'), {
    flag: 'on',
    stdin: `{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":0${minBase + 3600}}}}`,
  });
  assert.equal(unquoted08Ts.status, 0);
  assert.match(unquoted08Ts.stdout, /^\[PURITANICAL\] Session: █░░░░░░░░░ 10% ⟳(5[89]m|1h[01]m)$/);

  // Leading-zero octal-looking timestamp (08000s ahead) must not be interpreted as octal.
  const octal020Ts = runStatusline(under(root, 'unquoted-020-ts'), {
    flag: 'on',
    stdin: `{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":0${minBase + 7200}}}}`,
  });
  assert.equal(octal020Ts.status, 0);
  assert.match(octal020Ts.stdout, /^\[PURITANICAL\] Session: █░░░░░░░░░ 10% ⟳(1h5[89]m|2h[01]m)$/);

  const quotedTs = runStatusline(under(root, 'quoted-ts'), {
    flag: 'on',
    stdin: JSON.stringify({ rate_limits: { five_hour: { used_percentage: 10, resets_at: '09999999999' } } }),
  });
  assert.equal(quotedTs.status, 0);
  assert.equal(quotedTs.stdout, '[PURITANICAL] Session: █░░░░░░░░░ 10%');
});

test('statusline.sh enforces byte caps, symlink refusal, directory checks and path handling', (t) => {
  if (!BASH) { t.skip('bash unavailable'); return; }
  const root = tempRoot(t, 'puritanical-sl-sec-');

  // 64-byte flag cap
  assert.equal(runStatusline(under(root, 'cap62'), { flag: ' '.repeat(62) + 'on' }).stdout, '[PURITANICAL]');
  assert.equal(runStatusline(under(root, 'cap63'), { flag: ' '.repeat(63) + 'on' }).stdout, '');
  assert.equal(runStatusline(under(root, 'cap64'), { flag: ' '.repeat(64) + 'on' }).stdout, '');

  // Huge 1 MB flag and stats remain bounded and fast
  const hugeFlagOk = runStatusline(under(root, 'huge-flag-ok'), {
    flag: Buffer.concat([Buffer.from('on'), Buffer.alloc(1024 * 1024, 0x20)]),
    stats: Buffer.concat([Buffer.from('{"savedChars":4000}'), Buffer.alloc(1024 * 1024, 0x20)]),
  });
  assert.equal(hugeFlagOk.status, 0);
  assert.equal(hugeFlagOk.stdout, '[PURITANICAL] ⇣1k tok');

  const hugeFlagBad = runStatusline(under(root, 'huge-flag-bad'), {
    flag: Buffer.alloc(1024 * 1024, 0x61),
  });
  assert.equal(hugeFlagBad.status, 0);
  assert.equal(hugeFlagBad.stdout, '');

  const hugeStatsNul = runStatusline(under(root, 'huge-stats-nul'), {
    flag: 'on',
    stats: Buffer.alloc(1024 * 1024, 0),
  });
  assert.equal(hugeStatsNul.status, 0);
  assert.equal(hugeStatsNul.stdout, '[PURITANICAL]');

  // Huge 1 MB stdin (valid JSON past 1 MB still parsed cleanly)
  const hugeStdin = Buffer.concat([
    Buffer.alloc(1024 * 1024, 0x61),
    Buffer.from('{"rate_limits":{"five_hour":{"used_percentage":42}}}'),
  ]);
  const hugeInRes = runStatusline(under(root, 'huge-stdin'), { flag: 'on', stdin: hugeStdin });
  assert.equal(hugeInRes.status, 0);
  assert.equal(hugeInRes.stdout, '[PURITANICAL] Session: ████░░░░░░ 42%');

  // Unclosed 1 MB keys must not stall
  const unclosedRes = runStatusline(under(root, 'huge-unclosed'), {
    flag: 'on',
    stdin: '"five_hour":{'.repeat(80000),
  });
  assert.equal(unclosedRes.status, 0);
  assert.equal(unclosedRes.stdout, '[PURITANICAL]');

  // Directories instead of regular files
  assert.equal(runStatusline(under(root, 'flag-dir'), { flagDir: true }).stdout, '');
  assert.equal(runStatusline(under(root, 'stats-dir'), { flag: 'on', statsDir: true }).stdout, '[PURITANICAL]');

  // Special characters in CLAUDE_CONFIG_DIR and HOME fallback
  const special = runStatusline(under(root, "dir with spaces (1) & 'quote'"), {
    flag: 'on',
    stats: '{"savedChars":8000}',
  });
  assert.equal(special.stdout, '[PURITANICAL] ⇣2k tok');

  const homeRoot = under(root, 'fake-home');
  const homeRes = runStatusline(under(homeRoot, '.claude'), {
    flag: 'on',
    stats: '{"savedChars":8000}',
    home: homeRoot,
  });
  assert.equal(homeRes.stdout, '[PURITANICAL] ⇣2k tok');

  // Symlink guards (skip cleanly if OS refuses symlinks)
  if (canSymlink(root)) {
    const secretFlag = under(root, 'secret-flag');
    const secretStats = under(root, 'secret-stats');
    writeText(secretFlag, 'on');
    writeText(secretStats, '{"savedChars":4000}');
    assert.equal(runStatusline(under(root, 'sym-flag'), { flagSymlink: secretFlag }).stdout, '');
    assert.equal(runStatusline(under(root, 'sym-stats'), { flag: 'on', statsSymlink: secretStats }).stdout, '[PURITANICAL]');
  }
});

test('statusline.sh Bash 3.2 lowercase fallback matches ASCII lowercasing', (t) => {
  if (!BASH) { t.skip('bash unavailable'); return; }
  const src = readText(SCRIPT);
  const start = src.indexOf('  local s=$1 ch idx');
  const end = src.indexOf('\n}\n', start);
  assert.ok(start > 0 && end > start, 'to_lower fallback body found');
  const body = src.slice(start, end);
  const probe = `LC_ALL=C\nto_lower_32() {\n${body}\n}\nto_lower_32 "On-OFF_123!Z"\nprintf '%s' "$OUT"`;
  const res = spawnSync(BASH, ['-c', probe], { encoding: 'utf8' });
  assert.equal(res.status, 0);
  assert.equal(res.stdout, 'on-off_123!z');
});
