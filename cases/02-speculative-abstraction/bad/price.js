class Formatter {
  format() {
    throw new Error('not implemented');
  }
}

class CentsFormatter extends Formatter {
  constructor(symbol = '$') {
    super();
    this.symbol = symbol;
  }

  format(cents) {
    return `${this.symbol}${(cents / 100).toFixed(2)}`;
  }
}

const formatters = { cents: new CentsFormatter() };

const formatPrice = (cents) => formatters.cents.format(cents);

module.exports = { formatPrice };
