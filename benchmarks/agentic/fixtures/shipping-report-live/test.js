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
