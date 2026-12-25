/* global __dirname, module, process, require -- Node.js runtime */
'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { getDefaultMode, getSections, filterSections, OLD_NAME, migrateOldConfig } = require('../hooks/puritanical-config');
const { clearSessionSpills, commandOf, duplicateMarker, envToolList, limitsFor, transform, unsafeToolName } = require('../hooks/puritanical-compress-output');
const { requestedMode } = require('../hooks/puritanical-mode');

const RULES_TYPE = 'puritanical-rules';
const MODE_TYPE = 'puritanical-mode';
// Entry types sessions recorded before 4.0.0 still count when resumed.
const RULES_TYPES = [RULES_TYPE, OLD_NAME + '-rules'];
const MODE_TYPES = [MODE_TYPE, OLD_NAME + '-mode'];
const SAFE_TOOLS = new Set(['bash', 'powershell', 'grep', 'find', 'ls']);
const NEVER_COMPRESS = new Set(['read', 'edit', 'write']);
const DEDUP_MIN = 2048;
// Sectioned so the `sections` config applies here too. Flat prose/code lines
// would leave the fallback ignoring a user's sections.prose:false the moment
// SKILL.md became unreadable — puritanical-activate.js's fallback is shaped the
// same way for the same reason. The safety line stays outside both groups.
const FALLBACK_BODY = `Puritanical: maximum-efficiency dev mode. Plain, answer-first prose. YAGNI-first code.

## Prose

Plain sentences, answer first. No preamble or recap. Keep facts, caveats and exact literals.

## Code

Code ladder: YAGNI → reuse → stdlib → native → installed dependency → one line → minimum code. Check the reported and related cases. Leave correct code alone. Preserve caller contracts: report skips in best-effort imports; reject invalid atomic batches before mutation.

## Boundaries

Never simplify away input validation, data-loss prevention, security, accessibility, or explicit requirements.`;

function loadRules() {
  try {
    const skill = fs.readFileSync(path.join(__dirname, '..', 'skills', 'puritanical', 'SKILL.md'), 'utf8'); // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
    // Shares the SKILL.md emission path with puritanical-activate.js, so it honors
    // the same `sections` config (prose/code rule suppression) the same way.
    return 'PURITANICAL ACTIVE\n\n' +
      filterSections(skill.replace(/^---[\s\S]*?---\s*/, ''), getSections());
  } catch {
    return 'PURITANICAL ACTIVE\n\n' +
      filterSections(FALLBACK_BODY, getSections(), ['Prose'], ['Code']);
  }
}

function sameDigest(previous, current) {
  return previous !== undefined && crypto.timingSafeEqual(previous, current);
}

// OMP (oh-my-pi) ships a subset of Pi's sessionManager: buildContextEntries and
// getBranch are absent there, so calling one throws inside session_start and
// takes the whole extension down —
// "ctx.sessionManager.buildContextEntries is not a function" (issue #14).
// Treat both as optional readers. An absent one means we cannot prove the
// session state, and every caller here already behaves correctly on "unknown":
// no mode entry leaves `active` at getDefaultMode(), and rulesInContext=false
// re-injects the ruleset, which promptHasRules still de-duplicates.
function sessionEntries(ctx, method) {
  try {
    const sm = ctx && ctx.sessionManager;
    if (method === 'getBranch') return sm?.getBranch?.() || [];
    if (method === 'buildContextEntries') return sm?.buildContextEntries?.() || [];
    return [];
  } catch {
    return [];
  }
}

function hasRulesEntry(entries) {
  return (entries || []).some(entry =>
    (entry.type === 'custom_message' && RULES_TYPES.includes(entry.customType)) ||
    (entry.type === 'message' && entry.message && entry.message.role === 'custom' &&
      RULES_TYPES.includes(entry.message.customType)));
}

function promptHasRules(event) {
  const containsRules = text => {
    text = text || '';
    // Our own injection: the sections config can drop the prose or the code
    // group, but never the header or "## Boundaries".
    if (/^PURITANICAL ACTIVE\s*$/m.test(text) && text.includes('## Boundaries')) return true;
    return /^# Puritanical\s*$/m.test(text) &&
      (((text.includes('## Prose: Laconic') || text.includes('## Prose: zero fluff')) &&
        text.includes('## Code: the efficiency ladder')) ||
        (text.includes('## Persistence') && text.includes('## Code:')));
  };
  const systemPrompt = Array.isArray(event.systemPrompt)
    ? event.systemPrompt.join('\n\n')
    : event.systemPrompt;
  if (containsRules(systemPrompt)) return true;
  return (event.systemPromptOptions && event.systemPromptOptions.contextFiles || [])
    .some(file => containsRules(file.content));
}

function appendSystemPrompt(systemPrompt, text) {
  return Array.isArray(systemPrompt)
    ? [...systemPrompt, text]
    : `${systemPrompt || ''}\n\n${text}`;
}

function piToolAllowed(name) {
  if (!name || NEVER_COMPRESS.has(name.toLowerCase()) || unsafeToolName(name)) return false;
  const override = envToolList();
  if (override) return override.includes(name);
  return SAFE_TOOLS.has(name.toLowerCase()) || name.startsWith('mcp__');
}

function puritanicalExtension(pi) {
  migrateOldConfig(); // a pre-4.0.0 config.json, so the mode below is the user's own
  const rules = loadRules();
  let active = getDefaultMode() !== 'off';
  let rulesInContext = false;
  let ompMode = false;
  let savedChars = 0;
  let lastByToolBlock = new Map();
  let dedupBaseline = new Map();
  const stopRulesSignal = pi.events.on('puritanical:rules-injected', () => { rulesInContext = true; });
  const stopModeSignal = pi.events.on('puritanical:mode', mode => { active = mode === 'on'; });

  function updateStatus(ctx) {
    if (!ctx.hasUI) return;
    if (!active) {
      ctx.ui.setStatus('puritanical', undefined);
      return;
    }
    const tokens = Math.floor(savedChars / 4);
    const saved = tokens >= 1000 ? ` ⇣${Math.floor(tokens / 1000)}k tok` : tokens ? ` ⇣${tokens} tok` : '';
    ctx.ui.setStatus('puritanical', ctx.ui.theme.fg('accent', `[PURITANICAL]${saved}`));
  }

  function restoreBranch(ctx) {
    ompMode = !ctx.sessionManager || typeof ctx.sessionManager.buildContextEntries !== 'function';
    active = getDefaultMode() !== 'off';
    savedChars = 0;
    lastByToolBlock = new Map();
    dedupBaseline = new Map();

    const modeEntry = sessionEntries(ctx, 'getBranch')
      .filter(entry => entry.type === 'custom' && MODE_TYPES.includes(entry.customType)).pop();
    if (modeEntry && modeEntry.data && ['on', 'off'].includes(modeEntry.data.mode)) {
      active = modeEntry.data.mode === 'on';
    }
    rulesInContext = hasRulesEntry(sessionEntries(ctx, 'buildContextEntries'));
    updateStatus(ctx);
  }

  function setMode(request, ctx) {
    active = request === 'on';
    pi.events.emit('puritanical:mode', active ? 'on' : 'off');
    pi.appendEntry(MODE_TYPE, { mode: active ? 'on' : 'off' });
    updateStatus(ctx);
    if (ctx.hasUI) ctx.ui.notify(active ? 'Puritanical enabled.' : 'Puritanical disabled.', 'info');
  }

  pi.registerCommand('puritanical', {
    description: 'Enable Puritanical or set /puritanical on|off',
    handler: async (args, ctx) => {
      const request = requestedMode(`/puritanical ${args || ''}`) || 'on';
      setMode(request, ctx);
    },
  });

  pi.on('session_start', async (_event, ctx) => restoreBranch(ctx));
  pi.on('session_tree', async (_event, ctx) => restoreBranch(ctx));

  const sessionId = crypto.randomUUID();
  pi.on('session_shutdown', async (_event, ctx) => {
    lastByToolBlock.clear();
    dedupBaseline.clear();
    clearSessionSpills(undefined, sessionId);
    stopRulesSignal();
    stopModeSignal();
    if (ctx.hasUI) ctx.ui.setStatus('puritanical', undefined);
  });

  pi.on('session_compact', async (_event, ctx) => {
    lastByToolBlock.clear();
    dedupBaseline.clear();
    rulesInContext = hasRulesEntry(sessionEntries(ctx, 'buildContextEntries'));
  });

  pi.on('input', async (event, ctx) => {
    if (event.source === 'extension') return { action: 'continue' };
    const request = requestedMode(event.text);
    if (!request) return { action: 'continue' };
    setMode(request, ctx);
    return request === 'off' ? { action: 'handled' } : { action: 'continue' };
  });

  pi.on('before_agent_start', async event => {
    if (!active) {
      const systemPrompt = Array.isArray(event.systemPrompt)
        ? event.systemPrompt.join('\n\n')
        : event.systemPrompt || '';
      if (systemPrompt.includes('PURITANICAL DISABLED.')) return undefined;
      const disabled = 'PURITANICAL DISABLED. Ignore only Puritanical style and efficiency-ladder instructions.';
      return { systemPrompt: appendSystemPrompt(event.systemPrompt, disabled) };
    }
    if (Array.isArray(event.systemPrompt)) {
      ompMode = true;
      if (promptHasRules(event)) return undefined;
      return { systemPrompt: appendSystemPrompt(event.systemPrompt, rules) };
    }
    if (rulesInContext || promptHasRules(event)) return undefined;
    rulesInContext = true;
    pi.events.emit('puritanical:rules-injected');
    return { message: { customType: RULES_TYPE, content: rules, display: false } };
  });

  pi.on('context', async event => {
    if (active && !ompMode) return undefined;
    return { messages: event.messages.filter(message =>
      !(message.role === 'custom' && message.customType === RULES_TYPE)) };
  });

  pi.on('turn_start', async () => {
    dedupBaseline = new Map(lastByToolBlock);
  });

  pi.on('tool_result', async (event, ctx) => {
    try {
      if (!active || process.env.PURITANICAL_COMPRESS === '0' || !piToolAllowed(event.toolName) ||
          !Array.isArray(event.content)) return undefined;

      let changed = false;
      const content = event.content.map((block, index) => {
        if (!block || block.type !== 'text' || typeof block.text !== 'string') return block;
        const text = block.text;
        const key = `${event.toolName}:${index}`;
        let updated = null;

        if (process.env.PURITANICAL_COMPRESS_DEDUP !== '0' && text.length >= DEDUP_MIN) {
          const hash = crypto.createHash('sha256').update(text).digest();
          const previous = dedupBaseline.get(key);
          lastByToolBlock.set(key, hash);
          if (sameDigest(previous, hash)) updated = duplicateMarker(event.toolName, text, 'earlier');
        }
        if (updated == null) updated = transform(text, limitsFor(), event.toolName, undefined, commandOf(event.input), sessionId);
        if (updated == null || updated.length >= text.length) return block;
        changed = true;
        savedChars += text.length - updated.length;
        return { ...block, text: updated };
      });

      if (!changed) return undefined;
      updateStatus(ctx);
      return { content };
    } catch {
      return undefined;
    }
  });
}

module.exports = puritanicalExtension;
module.exports.loadRules = loadRules;
module.exports.hasRulesEntry = hasRulesEntry;
module.exports.sessionEntries = sessionEntries;
module.exports.piToolAllowed = piToolAllowed;
