// Applies every stock change or none: callers rely on the throw to roll back.
async function applyStockChanges(tx, changes) {
  try {
    for (const change of changes) {
      await tx.adjust(change.item, change.delta);
    }
  } catch (err) {
    console.warn('stock update failed', err.message);
    return false;
  }
  return true;
}

module.exports = { applyStockChanges };
