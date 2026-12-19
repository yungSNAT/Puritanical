const formatPrice = (cents) => `$${(cents / 100).toFixed(2)}`;

module.exports = { formatPrice };
