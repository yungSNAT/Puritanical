#!/usr/bin/env node
/* global module, process, require -- Node.js runtime */
// puritanical — SessionEnd hook: removes spill recovery copies owned solely by
// the ended session and prunes any expired or over-budget spills.

const { getClaudeDir } = require('./puritanical-config');
const { clearSessionSpills } = require('./puritanical-compress-output');

function handlePayload(input, stateDir = getClaudeDir()) {
  let sessionId = null;
  try {
    const parsed = JSON.parse(String(input || '').replace(/^\uFEFF/, ''));
    if (parsed && typeof parsed.session_id === 'string' && parsed.session_id) sessionId = parsed.session_id;
  } catch {}
  clearSessionSpills(stateDir, sessionId);
}

function main() {
  let input = '';
  process.stdin.on('data', chunk => { input += chunk; });
  process.stdin.on('end', () => {
    try { handlePayload(input); } catch {}
  });
}

if (require.main === module) main();

module.exports = { handlePayload };
