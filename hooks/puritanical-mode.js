/* global module, require -- Node.js runtime */
'use strict';

// Shared mode-directive parser backed by puritanical-core.wasm.
// Harness adapters decide how to persist mode.
const { requestedMode } = require('./puritanical-core-wasm.cjs');

module.exports = { requestedMode };
