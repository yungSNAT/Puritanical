// puritanical — OpenCode plugin: tool-output compression (the input axis).
//
// Prompt-side rules (the fenced ruleset the installer writes into the global
// OpenCode config root's AGENTS.md) shrink what the model WRITES. This plugin
// shrinks what it READS: oversized tool results (bash dumps, subagent reports,
// web fetches, MCP payloads) get their repetitive middle elided — head kept,
// tail kept, error lines salvaged — before the model sees them. Deterministic,
// zero LLM, zero network. Read/Edit/Write output is never touched.
//
// OpenCode exposes two relevant plugin hooks. `tool.execute.after` receives a
// completed tool result whose `output.output` is the plain text the model will
// see; mutating it in place also persists onto the stored tool part, so every
// later turn reuses the compressed form. `experimental.chat.messages.transform`
// runs just before parts are converted to model messages, a request-time safety
// net that re-compresses any full output the store still holds (e.g. recorded
// before this plugin was installed). Neither needs a schema rebuild.
//
// Load it by installing via `npx @yungsnat/puritanical@latest --only opencode`, which drops this file
// and the shared compressor core into the configured OpenCode plugins dir. OpenCode
// loads every file in that dir at startup.
//
// Tunables (shared with the Claude/Pi/Copilot compressor, see puritanical-config):
//   PURITANICAL_COMPRESS=0            kill switch
//   PURITANICAL_DEFAULT_MODE=off      disable by default (env or ~/.config/puritanical)
//   PURITANICAL_COMPRESS_MAX_CHARS    elision threshold and final OpenCode bound
//   PURITANICAL_COMPRESS_TOOLS=bash,… override the tool allowlist

import { createRequire } from 'module';
import path from 'path';
import { fileURLToPath } from 'url';

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));

// The compressor core is CommonJS. When installed by `puritanical --only opencode`
// it sits in ./puritanical-hooks/; running straight from the repo it's ../../hooks/.
// Each loader is a literal require; the first one that resolves wins.
function loadFrom(loaders) {
  for (const load of loaders) {
    try { return load(); }
    catch (e) { if (e && e.code !== 'MODULE_NOT_FOUND' && e.code !== 'ERR_MODULE_NOT_FOUND') throw e; }
  }
  return null;
}

const core = loadFrom([
  () => require('./puritanical-hooks/puritanical-compress-output.js'),
  () => require('../../hooks/puritanical-compress-output.js'),
]);
const config = loadFrom([
  () => require('./puritanical-hooks/puritanical-config.js'),
  () => require('../../hooks/puritanical-config.js'),
]) || { getDefaultMode: () => 'on' };

const compressForOpencode = core && core.compressForOpencode;
const clearSessionSpills = core && core.clearSessionSpills;
const recordSavings = core && core.recordSavings;
const getDefaultMode = config.getDefaultMode || (() => 'on');
const getOpencodeStateDir = config.getOpencodeStateDir || config.getOpencodeDir || (() => path.dirname(__dirname));

// Already compressed: our elision marker. Skip such text so a second pass
// (messages.transform after tool.execute.after already ran) never nests a
// marker or eats an earlier salvage block. Keeps compression idempotent.
const PURITANICAL_MARK = '[puritanical:';
const getOpencodeMaxChars = () =>
  (core && core.limitsFor && core.limitsFor().maxChars) || 8000;

// One completed tool part from messages.transform, compressed in place.
function compressToolPart(part, mode) {
  if (!part || part.type !== 'tool') return;
  const st = part.state;
  if (!st || st.status !== 'completed' || typeof st.output !== 'string') return;
  if (st.output.includes(PURITANICAL_MARK) && st.output.length <= getOpencodeMaxChars()) return;
  const updated = compressForOpencode(part.tool, st.output, { mode, command: st.input && st.input.command });
  if (updated != null && updated.length < st.output.length) {
    st.output = updated;
  }
}

export default async () => {
  return {
    // Compress oversized read-only tool output before the model sees it.
    // Never throws: a broken compressor must not break the tool pipeline.
    //
    // For outputs under OpenCode's on-disk store limits (~50 KB / 2000 lines)
    // output.output is the FULL text and mutating it here persists onto the
    // tool part's state.output — so every later turn sees the compressed form.
    // Larger outputs reach this hook already replaced by OpenCode with a notice
    // plus a retained tail; that tail still compresses here.
    'tool.execute.after': async (input, output) => {
      try {
        if (!compressForOpencode) return;
        // MCP tools can hand back a content[] array rather than a string;
        // built-ins give a string. Only the string case is ours to touch.
        if (!output || typeof output.output !== 'string') return;
        if (output.output.includes(PURITANICAL_MARK) && output.output.length <= getOpencodeMaxChars()) return;
        const original = output.output;
        const updated = compressForOpencode(input && input.tool, original, {
          mode: getDefaultMode(),
          sessionId: input && input.sessionID,
          callId: input && input.callID,
          command: input && input.args && input.args.command,
        });
        if (updated != null && updated.length < original.length) {
          output.output = updated;
          if (recordSavings) {
            recordSavings(original.length - updated.length, getOpencodeStateDir());
          }
        }
      } catch { /* keep the original output */ }
    },

    // Request-time safety net over completed tool parts. Runs after MCP
    // normalization and BEFORE OpenCode converts parts to model messages
    // (and before compaction summarization), so it re-applies compression to
    // any full output that reached the model store uncompressed — e.g. parts
    // recorded before this plugin was installed. Skips parts already carrying
    // our marker, so each part is compressed at most once; the elided original
    // still spills to disk exactly as it does on the tool.execute.after path.
    'experimental.chat.messages.transform': async (_input, output) => {
      try {
        if (!compressForOpencode) return;
        if (!output || !Array.isArray(output.messages)) return;
        const mode = getDefaultMode();
        for (const msg of output.messages) {
          const parts = msg && msg.parts;
          if (!Array.isArray(parts)) continue;
          for (const part of parts) compressToolPart(part, mode);
        }
      } catch { /* leave messages untouched */ }
    },

    event: async (input) => {
      try {
        const event = input && input.event;
        if (!clearSessionSpills || !event || event.type !== 'session.deleted') return;
        const props = event.properties || {};
        const sid = (props.info && props.info.id) || props.sessionID || null;
        clearSessionSpills(getOpencodeStateDir(), sid);
      } catch { /* best-effort cleanup */ }
    },
  };
};
