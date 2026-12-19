// Rounds to 2 decimal places.
function roundToCents(value) {
  return Math.round(value * 100) / 100;
}

module.exports = { roundToCents };
