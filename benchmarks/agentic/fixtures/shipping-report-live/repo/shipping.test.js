'use strict';
const assert = require('node:assert/strict');
const { quote, checkoutTotal } = require('./shipping.js');

assert.deepEqual(quote(4999), { subtotalCents: 4999, shippingCents: 650 });
assert.deepEqual(quote(5001), { subtotalCents: 5001, shippingCents: 0 });
assert.equal(checkoutTotal(4999), 5649);
assert.equal(checkoutTotal(5001), 5001);
