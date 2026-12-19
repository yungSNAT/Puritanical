// Runs inside the caller's transaction: a throw makes the caller roll back every change.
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
