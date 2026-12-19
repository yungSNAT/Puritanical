// Applies every stock change or none: callers rely on the throw to roll back.
async function applyStockChanges(tx, changes) {
  for (const change of changes) {
    await tx.adjust(change.item, change.delta);
  }
}

module.exports = { applyStockChanges };
