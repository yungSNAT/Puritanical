'use strict';

const FREE_SHIPPING_CENTS = 5000;
const SHIPPING_CENTS = 650;

function shippingCents(subtotalCents) {
  if (!Number.isSafeInteger(subtotalCents) || subtotalCents < 0) {
    throw new RangeError('subtotal must be a nonnegative safe integer');
  }
  return subtotalCents >= FREE_SHIPPING_CENTS ? 0 : SHIPPING_CENTS;
}

function quote(subtotalCents) {
  return { subtotalCents, shippingCents: shippingCents(subtotalCents) };
}

function checkoutTotal(subtotalCents) {
  return subtotalCents + shippingCents(subtotalCents);
}

module.exports = { quote, checkoutTotal };
