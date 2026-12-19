class Paginator {
  constructor(items, size) {
    this.items = items;
    this.size = size;
    this.cache = new Map();
  }

  page(n) {
    if (!this.cache.has(n)) {
      const start = (n - 1) * this.size;
      this.cache.set(n, this.items.slice(start, start + this.size));
    }
    return this.cache.get(n);
  }
}

function pageItems(items, page, size) {
  return new Paginator(items, size).page(page);
}

module.exports = { pageItems };
