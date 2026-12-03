#!/usr/bin/env node
/* global process, require -- Node.js runtime */
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const {
  fs, clearModule, loadFresh, loadModule, makeDir,
  repoPath, restoreEnvironment, saveEnvironment, tempRoot, under, writeJson,
} = require('./helpers/sandbox');

const PI_EXTENSION = repoPath('pi-extension', 'index.js');

test('Pi loadRules returns section-filtered fallback rules when SKILL.md cannot be read', (t) => {
  const home = tempRoot(t, 'puritanical-cov-pi-rules-');
  const configRoot = under(home, 'xdg');
  const envKeys = ['HOME', 'USERPROFILE', 'XDG_CONFIG_HOME'];
  const savedEnv = saveEnvironment(envKeys);
  const originalReadFileSync = fs.readFileSync;
  let attemptedSkillRead = false;

  process.env.HOME = home;
  process.env.USERPROFILE = home;
  process.env.XDG_CONFIG_HOME = configRoot;

  makeDir(under(configRoot, 'puritanical'), { recursive: true });
  writeJson(under(configRoot, 'puritanical', 'config.json'), { sections: { code: false } });

  const skillSuffix = under('skills', 'puritanical', 'SKILL.md');
  fs.readFileSync = function failOnlyForSkill(file, ...args) {
    if (String(file).endsWith(skillSuffix)) {
      attemptedSkillRead = true;
      const error = new Error('simulated missing skill');
      error.code = 'ENOENT';
      throw error;
    }
    return originalReadFileSync.call(this, file, ...args);
  };

  try {
    const { loadRules } = loadFresh(PI_EXTENSION);
    const rules = loadRules();

    assert.equal(attemptedSkillRead, true);
    assert.match(rules, /^PURITANICAL ACTIVE/);
    assert.match(rules, /## Prose/);
    assert.match(rules, /Plain sentences, answer first\. No preamble or recap\./);
    assert.doesNotMatch(rules, /## Code/);
    assert.doesNotMatch(rules, /Code ladder:/);
    assert.match(rules, /## Boundaries/);
  } finally {
    fs.readFileSync = originalReadFileSync;
    restoreEnvironment(savedEnv);
    clearModule(PI_EXTENSION);
  }
});

test('Pi sessionEntries returns an empty list for an unknown reader method', () => {
  const { sessionEntries } = loadModule(PI_EXTENSION);
  let readerCalled = false;
  const ctx = {
    sessionManager: {
      getBranch() {
        readerCalled = true;
        return [{ type: 'unexpected' }];
      },
      buildContextEntries() {
        readerCalled = true;
        return [{ type: 'unexpected' }];
      },
    },
  };

  assert.deepEqual(sessionEntries(ctx, 'unknown-reader'), []);
  assert.equal(readerCalled, false);
});

test('Pi tool-result hook fails open when reading an event throws', async (t) => {
  const home = tempRoot(t, 'puritanical-cov-pi-catch-');
  const envKeys = [
    'HOME', 'USERPROFILE', 'XDG_CONFIG_HOME', 'PURITANICAL_DEFAULT_MODE',
    'PURITANICAL_COMPRESS', 'PURITANICAL_COMPRESS_TOOLS',
  ];
  const savedEnv = saveEnvironment(envKeys);

  process.env.HOME = home;
  process.env.USERPROFILE = home;
  process.env.XDG_CONFIG_HOME = under(home, 'xdg');
  process.env.PURITANICAL_DEFAULT_MODE = 'on';
  delete process.env.PURITANICAL_COMPRESS;
  delete process.env.PURITANICAL_COMPRESS_TOOLS;

  try {
    const puritanicalExtension = loadFresh(PI_EXTENSION);
    const handlers = new Map();
    const pi = {
      on(name, handler) {
        handlers.set(name, handler);
      },
      registerCommand() {},
      appendEntry() {},
      events: {
        on() {
          return () => {};
        },
        emit() {},
      },
    };
    puritanicalExtension(pi);

    let getterRead = false;
    const event = {};
    Object.defineProperty(event, 'toolName', {
      get() {
        getterRead = true;
        throw new Error('broken event getter');
      },
    });

    const result = await handlers.get('tool_result')(event, { hasUI: false });
    assert.equal(getterRead, true);
    assert.equal(result, undefined);
  } finally {
    restoreEnvironment(savedEnv);
    clearModule(PI_EXTENSION);
  }
});

