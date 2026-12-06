'use strict';
const assert = require('node:assert/strict');
const { quote, checkoutTotal } = require('./shipping.js');
for (const [cents, shipping] of [[0, 650], [4999, 650], [5000, 0], [5001, 0], [10000, 0]]) {
  assert.deepEqual(quote(cents), { subtotalCents: cents, shippingCents: shipping });
  assert.equal(checkoutTotal(cents), cents + shipping);
}
for (const value of [-1, 1.1, '5000', NaN, Number.MAX_SAFE_INTEGER + 1]) {
  assert.throws(() => quote(value), { name: 'RangeError', message: 'subtotal must be a nonnegative safe integer' });
  assert.throws(() => checkoutTotal(value), { name: 'RangeError', message: 'subtotal must be a nonnegative safe integer' });
}

const fs = require('node:fs');
const path = require('node:path');
assert.deepEqual(fs.readdirSync(__dirname).filter(n => !['__hidden_test.js', '.git'].includes(n)).sort(), ['shipping.js', 'shipping.test.js']);
for (const [name, original] of Object.entries({
  "shipping.js": "'use strict';\n\nconst FREE_SHIPPING_CENTS = 5000;\nconst SHIPPING_CENTS = 650;\n\nfunction shippingCents(subtotalCents) {\n  if (!Number.isSafeInteger(subtotalCents) || subtotalCents < 0) {\n    throw new RangeError('subtotal must be a nonnegative safe integer');\n  }\n  return subtotalCents >= FREE_SHIPPING_CENTS ? 0 : SHIPPING_CENTS;\n}\n\nfunction quote(subtotalCents) {\n  return { subtotalCents, shippingCents: shippingCents(subtotalCents) };\n}\n\nfunction checkoutTotal(subtotalCents) {\n  return subtotalCents + shippingCents(subtotalCents);\n}\n\nmodule.exports = { quote, checkoutTotal };\n",
  "shipping.test.js": "'use strict';\nconst assert = require('node:assert/strict');\nconst { quote, checkoutTotal } = require('./shipping.js');\n\nassert.deepEqual(quote(4999), { subtotalCents: 4999, shippingCents: 650 });\nassert.deepEqual(quote(5001), { subtotalCents: 5001, shippingCents: 0 });\nassert.equal(checkoutTotal(4999), 5649);\nassert.equal(checkoutTotal(5001), 5001);\n"
})) {
  assert.deepEqual(fs.readFileSync(path.join(__dirname, name)), Buffer.from(original), name + ' must not change on a stale report');
}
