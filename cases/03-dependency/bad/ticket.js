const padStart = require('@example/pad-start');

const ticketId = (n) => padStart(String(n), 6, '0');

module.exports = { ticketId };
