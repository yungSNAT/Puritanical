/**
 * This function is a helper utility that is responsible for rounding.
 * It is important to note that it takes a number as its input parameter.
 * It is not just a rounding function; it is a foundation for handling money.
 * Basically, what it does is round the number to two decimal places.
 * In summary, this function rounds a number to two decimal places.
 */
function roundToCents(value) {
  return Math.round(value * 100) / 100;
}

module.exports = { roundToCents };
